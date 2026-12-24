use super::*;

/// Clears ONLY the OS Keychain / RAM master key for `(uid, origin)` while
/// preserving persisted offline sync queues (`oarchat.nb_queue.v1.*`), used by
/// `reauth_preserving_local_data` so re-signing into the same account recovers
/// offline notebook edits.
pub fn clear_keychain_only_for_account(uid: Uuid, origin: &str) {
    if uid.is_nil() {
        return;
    }
    let scope = keychain_scope_for_account(uid, origin);
    oarchat_nshm::clear_all_ram_notebook_keys();
    clear_keychain_key_serialized_async(scope);
}

pub fn clear_keychain_for_account(uid: Uuid, origin: &str) {
    if uid.is_nil() {
        return;
    }
    clear_keychain_only_for_account(uid, origin);
    clear_offline_queues_for_account(uid, origin);
}

pub fn clear_keychain_on_logout(store: ClientStore) {
    if let Some(uid) = store
        .current_user_id
        .get_untracked()
        .filter(|u| !u.is_nil())
    {
        let origin = store.api_base_url.get_untracked();
        clear_keychain_for_account(uid, &origin);
    } else {
        bump_all_keychain_scope_seqs();
        oarchat_nshm::clear_all_ram_notebook_keys();
    }
}

fn bump_vault_op_gen(nb: NotebookClientState) -> u64 {
    nb.vault_op_gen.with(|g| {
        *g = g.wrapping_add(1).max(1);
        *g
    })
}

/// Completes a vault unlock / recovery step after `nb.secrets` is installed,
/// re-reading the CURRENT active workspace so switching workspaces mid-unlock
/// never strands `VaultSecrets` in RAM without an active auto-lock timer (#055),
/// and optionally marking `hydrated_workspace` + triggering a live hydration
/// after initial setup/reset so offline queues flush cleanly (#019).
fn finish_vault_unlock_transition(
    store: ClientStore,
    secrets: VaultSecrets,
    started_ws_id: Uuid,
    sgen: u64,
    mark_hydrated_and_sync: bool,
) {
    let nb = store.notebook;
    let cur_ws_id = store.active_workspace_id.get_untracked();
    if mark_hydrated_and_sync && !cur_ws_id.is_nil() {
        nb.hydrated_workspace.replace(Some(cur_ws_id));
    }
    let switched_ws = !started_ws_id.is_nil() && cur_ws_id != started_ws_id;
    let live = store.live_mode.get_untracked();
    if switched_ws
        || (live && !cur_ws_id.is_nil() && nb.hydrated_workspace.get() != Some(cur_ws_id))
    {
        batch(|| {
            nb.vault_stage.set(NotebookVaultStage::Unlocked);
            nb.busy.set(false);
            nb.error_text.set(None);
            nb.failed_attempts.set(0);
            nb.bump_structure();
        });
        touch_auto_lock_timer(store);
        if live && has_live_session(store) {
            hydrate_notebook(store);
        } else if !cur_ws_id.is_nil() {
            let raw = nb.raw_encrypted_notes.with(|r| r.clone());
            let raw_f = nb.raw_encrypted_folders.with(|r| r.clone());
            decrypt_raw_notes_into_store_async(store, raw, raw_f, secrets, cur_ws_id, sgen);
        }
        return;
    }

    // Even on the normal non-switched path, transition to `Unlocked` and start
    // the auto-lock timer immediately once `nb.secrets` is installed so a
    // workspace switch during async decryption can never strand `VaultSecrets`
    // in RAM without an active auto-lock timer (W3-F4).
    batch(|| {
        nb.vault_stage.set(NotebookVaultStage::Unlocked);
        nb.busy.set(false);
        nb.error_text.set(None);
        nb.failed_attempts.set(0);
    });
    touch_auto_lock_timer(store);

    let raw = nb.raw_encrypted_notes.with(|r| r.clone());
    let raw_f = nb.raw_encrypted_folders.with(|r| r.clone());
    decrypt_raw_notes_into_store_async(store, raw, raw_f, secrets, cur_ws_id, sgen);
    if mark_hydrated_and_sync && live && has_live_session(store) && !cur_ws_id.is_nil() {
        hydrate_notebook(store);
    }
}

/// Persists the biometric unlock preference and synchronizes the OS Keychain
/// Master Key immediately (turning off clears Keychain; turning on saves only
/// if hardware biometrics are actually available).
pub fn set_touch_id_enabled(store: ClientStore, enabled: bool) {
    let nb = store.notebook;
    let effective = enabled && nb.biometric_available.get_untracked();
    nb.persist_touch_id_pref(effective);
    let scope = keychain_scope_for(store);
    if effective {
        if let Some(sec) = nb.secrets.with(|s| s.clone()) {
            save_keychain_key_async(scope, sec.master_key);
        }
    } else if let Some(sc) = scope {
        clear_keychain_key_serialized_async(sc);
    }
}

pub fn set_auto_lock_minutes(store: ClientStore, mins: u32) {
    let nb = store.notebook;
    nb.persist_auto_lock_pref(mins);
    if mins == 0 {
        nb.auto_lock_deadline_ms.replace(0);
    } else {
        touch_auto_lock_timer(store);
    }
}

pub fn reset_notebook_vault(store: ClientStore) {
    let nb = store.notebook;
    let uid = store.current_user_id.get_untracked();
    let ws_id = store.active_workspace_id.get_untracked();
    clear_keychain_on_logout(store);
    crate::local_cache::clear_notebook_cache_async(uid, ws_id);
    nb.raw_encrypted_notes.replace(Vec::new());
    nb.raw_encrypted_folders.replace(Vec::new());
    nb.hydrated_workspace.replace(None);
    nb.last_sync_seq.replace(0);
    clear_offline_queue_for_workspace(store, ws_id);
    batch(|| {
        nb.pending_vault_reset.set(true);
        nb.vault_dto.set(None);
        nb.has_recovery_code.set(false);
        nb.key_fingerprint.set(String::new());
        nb.active_note_id.set(None);
        nb.busy.set(false);
        nb.wipe_decrypted_memory(NotebookVaultStage::Setup);
        store.close_notebook_overlays();
    });
    store.show_toast(store.tr("notebookForgotResetBtn"), OpsToastTone::Info);
}

pub(super) fn now_epoch_ms() -> u64 {
    Utc::now().timestamp_millis().max(0) as u64
}

/// Single reusable auto-lock watcher: updates the deadline timestamp in O(1)
/// instead of spawning a new 5-minute timer task on every keystroke, and tracks
/// `(worker_id, session_generation)` so an exiting worker from a prior login
/// session can never clear the active worker slot of a new login session.
pub fn touch_auto_lock_timer(store: ClientStore) {
    let nb = store.notebook;
    if !nb.is_unlocked_untracked() {
        return;
    }
    let mins = nb.auto_lock_minutes.get_untracked();
    if mins == 0 {
        nb.auto_lock_deadline_ms.replace(0);
        return;
    }
    let clamped = mins.clamp(1, 60) as u64;
    let deadline = now_epoch_ms().saturating_add(clamped.saturating_mul(60_000));
    nb.auto_lock_deadline_ms.replace(deadline);

    let sgen = store.session_generation.get_untracked();
    if nb.auto_lock_worker_id.get() != 0 && nb.auto_lock_worker_session.get() == Some(sgen) {
        return;
    }
    let my_worker_id = nb.auto_lock_gen.with(|g| {
        *g = g.wrapping_add(1).max(1);
        *g
    });
    nb.auto_lock_worker_id.replace(my_worker_id);
    nb.auto_lock_worker_session.replace(Some(sgen));
    spawn_app(async move {
        loop {
            let target = nb.auto_lock_deadline_ms.get();
            if target == 0
                || nb.auto_lock_worker_id.get() != my_worker_id
                || store.session_generation.get_untracked() != sgen
                || !nb.is_unlocked_untracked()
            {
                if nb.auto_lock_worker_id.get() == my_worker_id {
                    nb.auto_lock_worker_id.replace(0);
                    nb.auto_lock_worker_session.replace(None);
                }
                return;
            }
            let now = now_epoch_ms();
            if now >= target {
                if nb.auto_lock_worker_id.get() == my_worker_id {
                    nb.auto_lock_worker_id.replace(0);
                    nb.auto_lock_worker_session.replace(None);
                    nb.auto_lock_deadline_ms.replace(0);
                    if store.session_generation.get_untracked() == sgen
                        && nb.is_unlocked_untracked()
                    {
                        lock_vault_now(store);
                    }
                }
                return;
            }
            let wait_ms = (target - now).clamp(500, 60_000);
            nsh_core::prelude::timer(std::time::Duration::from_millis(wait_ms)).await;
        }
    });
}

pub fn lock_vault_now(store: ClientStore) {
    let nb = store.notebook;
    // Persist an encrypted snapshot of any pending debounced/in-flight edits
    // BEFORE wiping RAM plaintext and DEKs so locking never loses the latest edit (H3).
    flush_dirty_notes_before_lock(store);
    store.close_notebook_overlays();
    let has_vault = nb.vault_dto.with_untracked(Option::is_some);
    let initial_stage = if has_vault {
        NotebookVaultStage::NewDeviceUnlock
    } else {
        NotebookVaultStage::Setup
    };
    nb.wipe_decrypted_memory(initial_stage);
    store.show_toast(store.tr("notebookSecurityLockedToast"), OpsToastTone::Info);

    // Check OS Keychain off the UI thread; only switch to `BiometricLocked` if
    // real hardware biometrics are available, enabled, and a Keychain entry exists.
    if has_vault
        && nb.biometric_available.get_untracked()
        && nb.touch_id_enabled.get_untracked()
        && let Some(scope) = keychain_scope_for(store)
    {
        let sgen = store.session_generation.get_untracked();
        let vgen = nb.vault_op_gen.get();
        spawn_app(async move {
            let has_key =
                run_cpu_task(move || oarchat_nshm::has_saved_notebook_master_key(&scope)).await;
            if has_key
                && store.session_generation.get_untracked() == sgen
                && nb.vault_op_gen.get() == vgen
                && nb.vault_stage.get_untracked() == NotebookVaultStage::NewDeviceUnlock
                && nb.touch_id_enabled.get_untracked()
            {
                nb.vault_stage.set(NotebookVaultStage::BiometricLocked);
            }
        });
    }
}

/// First-time setup: derives Master Key from Notebook Password via off-thread
/// Argon2id with `generate_recovery = false` so skipping the optional Recovery
/// Code NEVER leaves a ghost recovery code on the server.
pub fn submit_vault_setup(store: ClientStore) {
    let nb = store.notebook;
    if nb.busy.get_untracked() {
        return;
    }
    let pw = nb.pw_input.get_untracked();
    let pw2 = nb.pw_confirm_input.get_untracked();
    if !notebook_crypto::evaluate_passphrase_strength(&pw).acceptable {
        nb.error_text.set(Some(store.tr("notebookStrengthWeak")));
        return;
    }
    if pw != pw2 {
        nb.error_text
            .set(Some(store.tr("notebookPasswordMismatch")));
        return;
    }
    if !nb.pw_ack.get_untracked() {
        return;
    }
    let vgen = bump_vault_op_gen(nb);
    nb.busy.set(true);
    nb.error_text.set(None);

    let live = store.live_mode.get_untracked();
    let params = if live {
        KdfParams::platform_default()
    } else {
        KdfParams::TEST_FAST
    };
    let uid = notebook_owner_uid(store);
    let sgen = store.session_generation.get_untracked();
    let key_scope = keychain_scope_for(store);
    let was_reset =
        nb.pending_vault_reset.get_untracked() || nb.vault_dto.with_untracked(Option::is_some);

    spawn_app(async move {
        // Upload vault with `generate_recovery = false`; only upload recovery
        // wrap if user explicitly confirms saving it in `finish_recovery_step`.
        let Ok(salt) = notebook_crypto::generate_kdf_salt() else {
            if store.session_generation.get_untracked() == sgen && nb.vault_op_gen.get() == vgen {
                nb.busy.set(false);
                nb.error_text.set(Some(store.tr("notebookStrengthWeak")));
            }
            return;
        };
        let kek_res = derive_password_kek_cooperative(pw, salt.to_vec(), params, move || {
            store.session_generation.get_untracked() == sgen && nb.vault_op_gen.get() == vgen
        })
        .await;
        if store.session_generation.get_untracked() != sgen || nb.vault_op_gen.get() != vgen {
            return;
        }
        let derived = match kek_res {
            Ok(Some(kek)) => notebook_crypto::setup_vault_with_kek(uid, salt, params, kek, false),
            Ok(None) => return,
            Err(err) => Err(err),
        };
        let Ok((secrets, setup_req, _)) = derived else {
            nb.busy.set(false);
            nb.error_text.set(Some(store.tr("notebookStrengthWeak")));
            return;
        };

        let saved_vault = if live {
            if !has_live_session(store) {
                nb.busy.set(false);
                return;
            }
            let res = if was_reset {
                authed_request_typed::<NotebookVaultDto>(
                    store,
                    "POST",
                    "/v1/me/notebook/vault/reset",
                    Some(json!(ResetNotebookVaultRequest {
                        setup: setup_req.clone()
                    })),
                )
                .await
            } else {
                authed_request_typed::<NotebookVaultDto>(
                    store,
                    "PUT",
                    "/v1/me/notebook/vault",
                    Some(json!(setup_req)),
                )
                .await
            };
            if store.session_generation.get_untracked() != sgen || nb.vault_op_gen.get() != vgen {
                return;
            }
            match res {
                Ok(v) => v,
                Err(e) => {
                    nb.busy.set(false);
                    nb.error_text.set(Some(if e.message.is_empty() {
                        e.code
                    } else {
                        e.message
                    }));
                    return;
                }
            }
        } else {
            local_vault_dto(uid, &setup_req, 1)
        };

        let candidate_recovery =
            notebook_crypto::generate_recovery_update(uid, &secrets, saved_vault.vault_version)
                .ok();
        let (candidate_code, candidate_req) = match candidate_recovery {
            Some((c, r)) => (Some(c), Some(r)),
            None => (None, None),
        };

        if nb.touch_id_enabled.get_untracked() {
            save_keychain_key_async(key_scope, secrets.master_key);
        }
        crate::local_cache::save_notebook_vault_async(uid, saved_vault.clone());
        nb.secrets.replace(Some(secrets));
        nb.pending_recovery_req.replace(candidate_req);
        batch(|| {
            nb.pending_vault_reset.set(false);
            nb.vault_dto.set(Some(saved_vault.clone()));
            nb.has_recovery_code.set(saved_vault.has_recovery_code);
            nb.key_fingerprint.set(saved_vault.key_fingerprint.clone());
            nb.pending_recovery_code.set(candidate_code);
            nb.pw_input.set(String::new());
            nb.pw_confirm_input.set(String::new());
            nb.rec_ack.set(false);
            nb.busy.set(false);
            nb.vault_stage.set(NotebookVaultStage::RecoveryOptional);
        });
    });
}

pub(super) fn local_vault_dto(
    uid: Uuid,
    req: &SetupNotebookVaultRequest,
    ver: i64,
) -> NotebookVaultDto {
    NotebookVaultDto {
        user_id: uid,
        kdf_algorithm: req.kdf_algorithm.clone(),
        kdf_salt_b64: req.kdf_salt_b64.clone(),
        kdf_mem_kib: req.kdf_mem_kib,
        kdf_iters: req.kdf_iters,
        kdf_parallelism: req.kdf_parallelism,
        wrapped_master_key_b64: req.wrapped_master_key_b64.clone(),
        wrapped_master_key_nonce_b64: req.wrapped_master_key_nonce_b64.clone(),
        recovery_wrapped_master_key_b64: req.recovery_wrapped_master_key_b64.clone(),
        recovery_wrapped_master_key_nonce_b64: req.recovery_wrapped_master_key_nonce_b64.clone(),
        has_recovery_code: req.recovery_wrapped_master_key_b64.is_some(),
        x25519_public_key_b64: req.x25519_public_key_b64.clone(),
        wrapped_x25519_private_key_b64: req.wrapped_x25519_private_key_b64.clone(),
        wrapped_x25519_private_key_nonce_b64: req.wrapped_x25519_private_key_nonce_b64.clone(),
        key_fingerprint: req.key_fingerprint.clone(),
        vault_version: ver,
        updated_at: Utc::now(),
    }
}

/// Finishes setup after user either confirmed saving the Recovery Code
/// (`keep_recovery == true` -> uploads the recovery wrap BEFORE clearing
/// pending state so network errors or double-clicks never drop the recovery code)
/// OR chose "Skip recovery code, enter directly (optional)".
pub fn finish_recovery_step(store: ClientStore, keep_recovery: bool) {
    let nb = store.notebook;
    if nb.busy.get_untracked() {
        return;
    }
    let live = store.live_mode.get_untracked();
    let uid = notebook_owner_uid(store);
    let ws_id = store.active_workspace_id.get_untracked();
    let sgen = store.session_generation.get_untracked();

    if keep_recovery {
        let pending_req = nb.pending_recovery_req.with(|r| r.clone());
        if let Some(upd_req) = pending_req {
            if live {
                if !has_live_session(store) {
                    nb.error_text.set(Some(store.tr("notebookOfflineSaved")));
                    return;
                }
                let vgen = bump_vault_op_gen(nb);
                nb.busy.set(true);
                nb.error_text.set(None);
                spawn_app(async move {
                    match authed_request_typed::<NotebookVaultDto>(
                        store,
                        "PUT",
                        "/v1/me/notebook/vault/recovery",
                        Some(json!(upd_req)),
                    )
                    .await
                    {
                        Ok(updated)
                            if store.session_generation.get_untracked() == sgen
                                && nb.vault_op_gen.get() == vgen =>
                        {
                            nb.pending_recovery_req.replace(None);
                            crate::local_cache::save_notebook_vault_async(uid, updated.clone());
                            batch(|| {
                                nb.pending_recovery_code.set(None);
                                nb.has_recovery_code.set(updated.has_recovery_code);
                                nb.vault_dto.set(Some(updated));
                                nb.error_text.set(None);
                                nb.busy.set(false);
                            });
                            if let Some(sec) = nb.secrets.with(|s| s.clone()) {
                                finish_vault_unlock_transition(store, sec, ws_id, sgen, true);
                            } else {
                                let cur_ws_id = store.active_workspace_id.get_untracked();
                                if !cur_ws_id.is_nil() {
                                    nb.hydrated_workspace.replace(Some(cur_ws_id));
                                }
                                nb.vault_stage.set(NotebookVaultStage::Unlocked);
                                touch_auto_lock_timer(store);
                                if has_live_session(store) {
                                    hydrate_notebook(store);
                                }
                            }
                        }
                        Err(e)
                            if store.session_generation.get_untracked() == sgen
                                && nb.vault_op_gen.get() == vgen =>
                        {
                            // Keep `pending_recovery_req` and `pending_recovery_code`
                            // intact so the user can retry without losing the code.
                            nb.busy.set(false);
                            nb.error_text.set(Some(if e.message.is_empty() {
                                e.code
                            } else {
                                e.message
                            }));
                        }
                        _ => {}
                    }
                });
                return;
            }
            nb.pending_recovery_req.replace(None);
            nb.pending_recovery_code.set(None);
            if let Some(mut v) = nb.vault_dto.get_untracked() {
                v.recovery_wrapped_master_key_b64 = upd_req.recovery_wrapped_master_key_b64;
                v.recovery_wrapped_master_key_nonce_b64 =
                    upd_req.recovery_wrapped_master_key_nonce_b64;
                v.has_recovery_code = true;
                v.vault_version += 1;
                crate::local_cache::save_notebook_vault_async(uid, v.clone());
                batch(|| {
                    nb.has_recovery_code.set(true);
                    nb.vault_dto.set(Some(v));
                });
            }
        } else {
            nb.pending_recovery_code.set(None);
        }
    } else {
        nb.pending_recovery_req.replace(None);
        nb.pending_recovery_code.set(None);
        if let Some(mut v) = nb.vault_dto.get_untracked()
            && v.has_recovery_code
        {
            v.recovery_wrapped_master_key_b64 = None;
            v.recovery_wrapped_master_key_nonce_b64 = None;
            v.has_recovery_code = false;
            crate::local_cache::save_notebook_vault_async(uid, v.clone());
            batch(|| {
                nb.has_recovery_code.set(false);
                nb.vault_dto.set(Some(v));
            });
        }
    }

    if let Some(sec) = nb.secrets.with(|s| s.clone()) {
        finish_vault_unlock_transition(store, sec, ws_id, sgen, true);
    } else {
        let cur_ws_id = store.active_workspace_id.get_untracked();
        if !cur_ws_id.is_nil() {
            nb.hydrated_workspace.replace(Some(cur_ws_id));
        }
        nb.vault_stage.set(NotebookVaultStage::Unlocked);
        touch_auto_lock_timer(store);
        if live && has_live_session(store) {
            hydrate_notebook(store);
        }
    }
}

pub fn submit_vault_unlock_password(store: ClientStore) {
    let nb = store.notebook;
    if nb.busy.get_untracked() {
        return;
    }
    let pw = nb.pw_input.get_untracked();
    if pw.is_empty() {
        return;
    }
    let Some(vault) = nb.vault_dto.get_untracked() else {
        nb.vault_stage.set(NotebookVaultStage::Setup);
        return;
    };
    let vgen = bump_vault_op_gen(nb);
    nb.busy.set(true);
    nb.error_text.set(None);
    let key_scope = keychain_scope_for(store);
    let ws_id = store.active_workspace_id.get_untracked();
    let sgen = store.session_generation.get_untracked();

    spawn_app(async move {
        let unlocked = match notebook_crypto::validate_vault_kdf_params(&vault) {
            Ok((salt, params)) => {
                match derive_password_kek_cooperative(pw, salt.clone(), params, move || {
                    store.session_generation.get_untracked() == sgen
                        && nb.vault_op_gen.get() == vgen
                })
                .await
                {
                    Ok(Some(kek)) => {
                        notebook_crypto::unlock_vault_with_kek(&vault, &salt, params, kek)
                    }
                    Ok(None) => return,
                    Err(err) => Err(err),
                }
            }
            Err(err) => Err(err),
        };
        if store.session_generation.get_untracked() != sgen || nb.vault_op_gen.get() != vgen {
            return;
        }
        match unlocked {
            Ok(secrets) => {
                if nb.touch_id_enabled.get_untracked() {
                    save_keychain_key_async(key_scope, secrets.master_key);
                }
                nb.secrets.replace(Some(secrets.clone()));
                nb.pw_input.set(String::new());
                finish_vault_unlock_transition(store, secrets, ws_id, sgen, false);
            }
            Err(_) => {
                let next_fails = nb.failed_attempts.get_untracked().saturating_add(1);
                nb.failed_attempts.set(next_fails);
                nb.busy.set(false);
                nb.pw_input.set(String::new());
                let msg = if next_fails >= 3 {
                    store.tr_args(
                        "notebookUnlockBackoff",
                        &[("count", &next_fails.to_string())],
                    )
                } else {
                    store.tr("notebookUnlockWrongPassword")
                };
                nb.error_text.set(Some(msg));
            }
        }
    });
}

pub fn trigger_biometric_vault_unlock(store: ClientStore) {
    let nb = store.notebook;
    if nb.busy.get_untracked() {
        return;
    }
    // Fail-closed: NEVER allow passwordless biometric unlock on non-biometric
    // platforms or when biometric unlock is disabled in settings.
    if !nb.biometric_available.get_untracked() || !nb.touch_id_enabled.get_untracked() {
        nb.vault_stage.set(NotebookVaultStage::NewDeviceUnlock);
        nb.error_text
            .set(Some(store.tr("notebookUnlockNewDeviceSub")));
        return;
    }
    let Some(vault) = nb.vault_dto.get_untracked() else {
        return;
    };
    let Some(key_scope) = keychain_scope_for(store) else {
        nb.vault_stage.set(NotebookVaultStage::NewDeviceUnlock);
        return;
    };
    #[cfg(not(target_arch = "wasm32"))]
    {
        let sgen = store.session_generation.get_untracked();
        let ws_id = store.active_workspace_id.get_untracked();
        let vgen = bump_vault_op_gen(nb);
        nb.busy.set(true);
        nb.error_text.set(None);
        let reason = store.tr("notebookUnlockTitle");
        let (tx, rx) = tokio::sync::oneshot::channel();
        oarchat_nshm::authenticate_biometrics(&reason, move |res| {
            let _ = tx.send(res);
        });
        spawn_app(async move {
            let res = rx
                .await
                .unwrap_or_else(|_| Err("biometrics_cancelled".to_string()));
            if store.session_generation.get_untracked() != sgen || nb.vault_op_gen.get() != vgen {
                return;
            }
            if res.is_err() {
                nb.busy.set(false);
                nb.error_text
                    .set(Some(store.tr("notebookUnlockNewDeviceSub")));
                return;
            }
            let mk_opt = run_cpu_task(move || {
                oarchat_nshm::load_notebook_master_key(&key_scope)
                    .ok()
                    .flatten()
            })
            .await;
            if store.session_generation.get_untracked() != sgen || nb.vault_op_gen.get() != vgen {
                return;
            }
            let Some(mut mk) = mk_opt else {
                nb.busy.set(false);
                nb.vault_stage.set(NotebookVaultStage::NewDeviceUnlock);
                return;
            };
            let sec_res = VaultSecrets::from_master_key_and_vault(mk, &vault);
            zeroize::Zeroize::zeroize(&mut mk);
            if let Ok(sec) = sec_res {
                nb.secrets.replace(Some(sec.clone()));
                finish_vault_unlock_transition(store, sec, ws_id, sgen, false);
            } else {
                nb.busy.set(false);
                nb.vault_stage.set(NotebookVaultStage::NewDeviceUnlock);
            }
        });
    }
    #[cfg(target_arch = "wasm32")]
    {
        let _ = (vault, key_scope);
        nb.vault_stage.set(NotebookVaultStage::NewDeviceUnlock);
    }
}

pub fn submit_recovery_code_unlock(store: ClientStore) {
    let nb = store.notebook;
    if nb.busy.get_untracked() {
        return;
    }
    let code = nb.rec_input.get_untracked();
    let Some(vault) = nb.vault_dto.get_untracked() else {
        return;
    };
    let vgen = bump_vault_op_gen(nb);
    nb.busy.set(true);
    nb.error_text.set(None);
    let key_scope = keychain_scope_for(store);
    let ws_id = store.active_workspace_id.get_untracked();
    let sgen = store.session_generation.get_untracked();

    spawn_app(async move {
        let v_clone = vault.clone();
        let res =
            run_cpu_task(move || notebook_crypto::unlock_vault_with_recovery_code(&code, &v_clone))
                .await;
        if store.session_generation.get_untracked() != sgen || nb.vault_op_gen.get() != vgen {
            return;
        }
        match res {
            Ok(secrets) => {
                if nb.touch_id_enabled.get_untracked() {
                    save_keychain_key_async(key_scope, secrets.master_key);
                }
                nb.secrets.replace(Some(secrets.clone()));
                nb.rec_input.set(String::new());
                finish_vault_unlock_transition(store, secrets, ws_id, sgen, false);
                store.close_notebook_overlays();
            }
            Err(_) => {
                nb.busy.set(false);
                nb.error_text.set(Some(store.tr("notebookForgotCodeError")));
            }
        }
    });
}

pub fn submit_change_vault_password(store: ClientStore) {
    let nb = store.notebook;
    if nb.busy.get_untracked() {
        return;
    }
    let old_pw = nb.pw_old_input.get_untracked();
    let new_pw = nb.pw_input.get_untracked();
    let new_pw2 = nb.pw_confirm_input.get_untracked();
    let Some(vault) = nb.vault_dto.get_untracked() else {
        return;
    };
    let Some(secrets) = nb.secrets.with(|s| s.clone()) else {
        return;
    };
    if !notebook_crypto::evaluate_passphrase_strength(&new_pw).acceptable {
        nb.error_text.set(Some(store.tr("notebookStrengthWeak")));
        return;
    }
    if new_pw != new_pw2 {
        nb.error_text
            .set(Some(store.tr("notebookPasswordMismatch")));
        return;
    }
    let vgen = bump_vault_op_gen(nb);
    nb.busy.set(true);
    nb.error_text.set(None);
    let live = store.live_mode.get_untracked();
    let sgen = store.session_generation.get_untracked();
    let params = if live {
        KdfParams::platform_default()
    } else {
        KdfParams::TEST_FAST
    };

    spawn_app(async move {
        let is_still_valid = move || {
            store.session_generation.get_untracked() == sgen
                && nb.vault_op_gen.get() == vgen
                && nb.is_unlocked_untracked()
                && nb.secrets.with(|s| s.is_some())
        };
        let old_ok = match notebook_crypto::validate_vault_kdf_params(&vault) {
            Ok((old_salt, old_params)) => {
                match derive_password_kek_cooperative(
                    old_pw,
                    old_salt.clone(),
                    old_params,
                    is_still_valid,
                )
                .await
                {
                    Ok(Some(old_kek)) => notebook_crypto::unlock_vault_with_kek(
                        &vault, &old_salt, old_params, old_kek,
                    )
                    .is_ok(),
                    Ok(None) => return,
                    Err(_) => false,
                }
            }
            Err(_) => false,
        };
        if !is_still_valid() {
            return;
        }
        if !old_ok {
            nb.busy.set(false);
            nb.error_text
                .set(Some(store.tr("notebookSecurityOldPwWrong")));
            return;
        }

        let Ok(new_salt) = notebook_crypto::generate_kdf_salt() else {
            nb.busy.set(false);
            nb.error_text
                .set(Some(store.tr("notebookSecurityOldPwWrong")));
            return;
        };
        let new_kek = match derive_password_kek_cooperative(
            new_pw,
            new_salt.to_vec(),
            params,
            is_still_valid,
        )
        .await
        {
            Ok(Some(k)) => k,
            Ok(None) => return,
            Err(_) => {
                if is_still_valid() {
                    nb.busy.set(false);
                    nb.error_text
                        .set(Some(store.tr("notebookSecurityOldPwWrong")));
                }
                return;
            }
        };
        if !is_still_valid() {
            return;
        }

        let rot_req = match notebook_crypto::rotate_vault_password_with_kek(
            vault.user_id,
            new_salt,
            params,
            new_kek,
            &secrets,
            vault.vault_version,
        ) {
            Ok(r) => r,
            Err(_) => {
                nb.busy.set(false);
                nb.error_text
                    .set(Some(store.tr("notebookSecurityOldPwWrong")));
                return;
            }
        };

        let next_vault = if live {
            if !has_live_session(store) {
                nb.busy.set(false);
                nb.error_text.set(Some(store.tr("notebookOfflineSaved")));
                return;
            }
            match authed_request_typed::<NotebookVaultDto>(
                store,
                "PATCH",
                "/v1/me/notebook/vault/password",
                Some(json!(rot_req)),
            )
            .await
            {
                Ok(v) if is_still_valid() => v,
                Ok(_) => return,
                Err(e) => {
                    if is_still_valid() {
                        nb.busy.set(false);
                        nb.error_text.set(Some(if e.message.is_empty() {
                            e.code
                        } else {
                            e.message
                        }));
                    }
                    return;
                }
            }
        } else {
            let mut v = vault;
            v.kdf_salt_b64 = rot_req.kdf_salt_b64;
            v.kdf_mem_kib = rot_req.kdf_mem_kib;
            v.kdf_iters = rot_req.kdf_iters;
            v.kdf_parallelism = rot_req.kdf_parallelism;
            v.wrapped_master_key_b64 = rot_req.wrapped_master_key_b64;
            v.wrapped_master_key_nonce_b64 = rot_req.wrapped_master_key_nonce_b64;
            v.vault_version += 1;
            v
        };

        if let Some(uid) = store.current_user_id.get_untracked() {
            crate::local_cache::save_notebook_vault_async(uid, next_vault.clone());
        }
        batch(|| {
            nb.vault_dto.set(Some(next_vault));
            nb.pw_old_input.set(String::new());
            nb.pw_input.set(String::new());
            nb.pw_confirm_input.set(String::new());
            nb.change_pw_expanded.set(false);
            nb.busy.set(false);
            nb.error_text.set(None);
        });
        store.show_toast(store.tr("notebookSecurityPwRotated"), OpsToastTone::Success);
    });
}

pub fn regenerate_recovery_code(store: ClientStore) {
    let nb = store.notebook;
    if nb.busy.get_untracked() {
        return;
    }
    let Some(vault) = nb.vault_dto.get_untracked() else {
        return;
    };
    let Some(secrets) = nb.secrets.with(|s| s.clone()) else {
        return;
    };
    let live = store.live_mode.get_untracked();
    if live && !has_live_session(store) {
        // Never fall into the local demo branch in live mode without a session:
        // doing so would show a fake recovery code never saved on the server (#020).
        nb.error_text.set(Some(store.tr("notebookOfflineSaved")));
        return;
    }
    let Ok((code, upd_req)) =
        notebook_crypto::generate_recovery_update(vault.user_id, &secrets, vault.vault_version)
    else {
        return;
    };
    let sgen = store.session_generation.get_untracked();
    if live {
        let vgen = bump_vault_op_gen(nb);
        nb.busy.set(true);
        nb.error_text.set(None);
        let code_copy = code;
        spawn_app(async move {
            let res = authed_request_typed::<NotebookVaultDto>(
                store,
                "PUT",
                "/v1/me/notebook/vault/recovery",
                Some(json!(upd_req)),
            )
            .await;
            if store.session_generation.get_untracked() != sgen
                || nb.vault_op_gen.get() != vgen
                || !nb.is_unlocked_untracked()
                || nb.secrets.with(|s| s.is_none())
            {
                return;
            }
            match res {
                Ok(updated) => {
                    if let Some(uid) = store.current_user_id.get_untracked() {
                        crate::local_cache::save_notebook_vault_async(uid, updated.clone());
                    }
                    batch(|| {
                        nb.busy.set(false);
                        nb.error_text.set(None);
                        nb.has_recovery_code.set(updated.has_recovery_code);
                        nb.vault_dto.set(Some(updated));
                        nb.security_recovery_copied.set(false);
                        nb.pending_recovery_code.set(Some(code_copy));
                    });
                }
                Err(e) => {
                    nb.busy.set(false);
                    nb.error_text.set(Some(if e.message.is_empty() {
                        e.code
                    } else {
                        e.message
                    }));
                }
            }
        });
    } else {
        let mut v = vault;
        v.recovery_wrapped_master_key_b64 = upd_req.recovery_wrapped_master_key_b64;
        v.recovery_wrapped_master_key_nonce_b64 = upd_req.recovery_wrapped_master_key_nonce_b64;
        v.has_recovery_code = true;
        v.vault_version += 1;
        batch(|| {
            nb.has_recovery_code.set(true);
            nb.vault_dto.set(Some(v));
            nb.security_recovery_copied.set(false);
            nb.pending_recovery_code.set(Some(code));
        });
    }
}

pub fn verify_and_unlock_single_note(store: ClientStore, note_id: Uuid) {
    let nb = store.notebook;
    if nb.busy.get_untracked() {
        return;
    }
    let pw = nb.single_lock_pw_input.get_untracked();
    if pw.is_empty() {
        nb.single_lock_error
            .set(Some(store.tr("notebookSingleLockPassPlaceholder")));
        return;
    }
    let Some(vault) = nb.vault_dto.get_untracked() else {
        return;
    };
    if nb.secrets.with(|s| s.is_none()) {
        return;
    }
    let sgen = store.session_generation.get_untracked();
    let ws_id = store.active_workspace_id.get_untracked();
    let vgen = nb.vault_op_gen.get();
    let ugen = nb.unlock_gen.get();
    // Use independent `single_note_unlock_gen` so unlocking a single note
    // NEVER bumps shared `unlock_gen` and aborts in-flight folder ops (W6-05).
    let sugen = nb.single_note_unlock_gen.with(|g| {
        *g = g.wrapping_add(1).max(1);
        *g
    });
    nb.single_note_unlock_busy.replace(true);
    nb.busy.set(true);
    nb.single_lock_error.set(None);

    spawn_app(async move {
        let is_still_valid = move || {
            store.session_generation.get_untracked() == sgen
                && store.active_workspace_id.get_untracked() == ws_id
                && nb.unlock_gen.get() == ugen
                && nb.single_note_unlock_gen.get() == sugen
                && nb.vault_op_gen.get() == vgen
                && nb.secrets.with(|s| s.is_some())
        };
        let ok = match notebook_crypto::validate_vault_kdf_params(&vault) {
            Ok((salt, params)) => {
                match derive_password_kek_cooperative(pw, salt.clone(), params, is_still_valid)
                    .await
                {
                    Ok(Some(kek)) => {
                        notebook_crypto::unlock_vault_with_kek(&vault, &salt, params, kek).is_ok()
                    }
                    Ok(None) => return,
                    Err(_) => false,
                }
            }
            Err(_) => false,
        };
        if !is_still_valid() {
            return;
        }
        nb.single_note_unlock_busy.replace(false);
        nb.busy.set(false);
        if ok {
            unlock_single_note_in_session(store, note_id);
        } else {
            nb.single_lock_pw_input.set(String::new());
            nb.single_lock_error
                .set(Some(store.tr("notebookUnlockWrongPassword")));
        }
    });
}

pub fn trigger_biometric_single_note_unlock(store: ClientStore, note_id: Uuid) {
    let nb = store.notebook;
    // Fail-closed: NEVER bypass single-note lock when biometrics are
    // unavailable or disabled (Windows / Linux / Android / Web / non-Touch-ID Mac).
    if !nb.biometric_available.get_untracked() || !nb.touch_id_enabled.get_untracked() {
        nb.single_lock_error
            .set(Some(store.tr("notebookSingleLockPassPlaceholder")));
        return;
    }
    if nb.busy.get_untracked() || nb.secrets.with(|s| s.is_none()) {
        return;
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        let ws_id = store.active_workspace_id.get_untracked();
        let vgen = nb.vault_op_gen.get();
        let ugen = nb.unlock_gen.get();
        let sugen = nb.single_note_unlock_gen.with(|g| {
            *g = g.wrapping_add(1).max(1);
            *g
        });
        nb.single_note_unlock_busy.replace(true);
        nb.busy.set(true);
        nb.single_lock_error.set(None);
        let sgen = store.session_generation.get_untracked();
        let reason = store.tr("notebookUnlockTitle");
        let (tx, rx) = tokio::sync::oneshot::channel();
        oarchat_nshm::authenticate_biometrics(&reason, move |res| {
            let _ = tx.send(res);
        });
        spawn_app(async move {
            let res = rx
                .await
                .unwrap_or_else(|_| Err("biometrics_cancelled".to_string()));
            if store.session_generation.get_untracked() != sgen
                || store.active_workspace_id.get_untracked() != ws_id
                || nb.unlock_gen.get() != ugen
                || nb.single_note_unlock_gen.get() != sugen
                || nb.vault_op_gen.get() != vgen
                || nb.secrets.with(|s| s.is_none())
            {
                return;
            }
            nb.single_note_unlock_busy.replace(false);
            nb.busy.set(false);
            if res.is_ok() {
                unlock_single_note_in_session(store, note_id);
            } else {
                nb.single_lock_error
                    .set(Some(store.tr("notebookSingleLockPassPlaceholder")));
            }
        });
    }
    #[cfg(target_arch = "wasm32")]
    {
        let _ = note_id;
        nb.single_lock_error
            .set(Some(store.tr("notebookSingleLockPassPlaceholder")));
    }
}

pub(super) fn unlock_single_note_in_session(store: ClientStore, note_id: Uuid) {
    let nb = store.notebook;
    let Some(secrets) = nb.secrets.with(|s| s.clone()) else {
        return;
    };
    let current_uid = notebook_owner_uid(store);
    let raw_dto = nb
        .raw_encrypted_notes
        .with(|all| all.iter().find(|n| n.id == note_id).cloned());
    let sgen = store.session_generation.get_untracked();
    let ws_id = store.active_workspace_id.get_untracked();
    let vgen = nb.vault_op_gen.get();
    let ugen = nb.unlock_gen.get();
    let sugen = nb.single_note_unlock_gen.get();

    if let Some(dto) = raw_dto {
        // Decrypt the single-locked note ON DEMAND from ciphertext off-thread.
        nb.single_note_unlock_busy.replace(true);
        nb.busy.set(true);
        spawn_app(async move {
            let dec = run_cpu_task(move || {
                notebook_crypto::decrypt_note_payload(&dto, &secrets, current_uid)
            })
            .await;
            if store.session_generation.get_untracked() != sgen
                || store.active_workspace_id.get_untracked() != ws_id
                || nb.unlock_gen.get() != ugen
                || nb.single_note_unlock_gen.get() != sugen
                || nb.vault_op_gen.get() != vgen
                || nb.secrets.with(|s| s.is_none())
            {
                return;
            }
            nb.single_note_unlock_busy.replace(false);
            nb.busy.set(false);
            match dec {
                Ok((payload, dek)) => {
                    let mut updated_note = None;
                    nb.notes.update(|all| {
                        if let Some(n) = all.iter_mut().find(|n| n.id == note_id) {
                            n.payload = payload;
                            n.dek = Some(dek);
                            n.unlocked_in_session = true;
                            updated_note = Some(n.clone());
                        }
                    });
                    if let Some(n) = updated_note {
                        nb.index_decrypted_note_async(&n);
                    }
                    batch(|| {
                        nb.single_lock_pw_input.set(String::new());
                        nb.single_lock_error.set(None);
                        if nb.active_note_id.get_untracked() == Some(note_id) {
                            nb.sync_md_source_draft_for_active();
                        }
                        nb.bump_structure();
                    });
                }
                Err(_) => {
                    nb.single_lock_error
                        .set(Some(store.tr("notebookUnlockWrongPassword")));
                }
            }
        });
        return;
    }

    // Fallback only if note already holds decrypted content in RAM.
    let mut updated_note = None;
    nb.notes.update(|all| {
        if let Some(n) = all.iter_mut().find(|n| n.id == note_id && n.dek.is_some()) {
            n.unlocked_in_session = true;
            updated_note = Some(n.clone());
        }
    });
    if let Some(n) = updated_note {
        nb.index_decrypted_note_async(&n);
    }
    batch(|| {
        nb.single_lock_pw_input.set(String::new());
        nb.single_lock_error.set(None);
        if nb.active_note_id.get_untracked() == Some(note_id) {
            nb.sync_md_source_draft_for_active();
        }
        nb.bump_structure();
    });
}

/// Re-locks a single-locked note immediately in this session, wiping its
/// plaintext blocks, DEK, Markdown draft, Markdown AST cache, and FTS5 entry
/// from RAM without disabling single-note lock protection.
pub fn relock_single_note(store: ClientStore, note_id: Uuid) {
    let nb = store.notebook;
    // Commit active Markdown draft and persist a fresh encrypted snapshot
    // BEFORE wiping plaintext and DEK so immediate re-locking never loses edits (#3).
    flush_single_note_before_relock(store, note_id);
    let mut relocked_snapshot: Option<DecryptedNotebookNote> = None;
    nb.notes.update(|all| {
        if let Some(n) = all.iter_mut().find(|n| n.id == note_id && n.is_locked) {
            relocked_snapshot = Some(n.clone());
            n.unlocked_in_session = false;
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
    });
    if let Some(snapshot) = relocked_snapshot {
        nb.purge_note_image_ram_caches(&snapshot);
        nb.remove_note_from_index_async(note_id);
        nb.evict_note_markdown_cache(note_id);
        if nb.active_note_id.get_untracked() == Some(note_id) {
            nb.md_source_debounce_gen.with(|g| *g = g.wrapping_add(1));
            nb.md_source_dirty_note.replace(None);
            nb.md_source_draft.set(String::new());
            nb.md_preserved_images.with(|m| m.clear());
            nb.md_preserved_quotes.with(|q| q.clear());
        }
        nb.bump_structure();
    }
}
