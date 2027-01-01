use super::*;

pub fn toggle_todo_instant(store: ClientStore, note_id: Uuid, block_id: &str) {
    let nb = store.notebook;
    let bid = block_id.to_string();
    let mut changed = false;
    nb.notes.update(|all| {
        if let Some(n) = all.iter_mut().find(|n| n.id == note_id && !n.is_trashed()) {
            for b in &mut n.payload.blocks {
                if let NoteBlock::Todo { id, done, .. } = b
                    && *id == bid
                {
                    *done = !*done;
                    n.updated_at = Utc::now();
                    changed = true;
                    break;
                }
            }
        }
    });
    if changed {
        nb.bump_structure();
        schedule_note_save(store, note_id);
    }
}

pub fn insert_block_into_note(store: ClientStore, note_id: Uuid, kind: &str) {
    let nb = store.notebook;
    let Some(note) = nb.find_active_note(note_id) else {
        return;
    };
    if note.is_locked_hidden() {
        return;
    }
    let id = format!("b_{}", Uuid::new_v4().simple());
    let mut focus_id = (kind != "divider").then(|| id.clone());
    let blk = match kind {
        "h2" => NoteBlock::Heading {
            id,
            level: 2,
            text: String::new(),
        },
        "todo" => NoteBlock::Todo {
            id,
            done: false,
            text: String::new(),
        },
        "callout" => NoteBlock::Callout {
            id,
            tone: "info".into(),
            title: String::new(),
            text: String::new(),
        },
        "code" => NoteBlock::Code {
            id,
            lang: String::new(),
            code: String::new(),
        },
        "quote" => NoteBlock::Quote {
            id,
            author: String::new(),
            channel_name: String::new(),
            channel_id: None,
            message_id: None,
            time_label: String::new(),
            text: String::new(),
        },
        "divider" => NoteBlock::Divider { id },
        _ => NoteBlock::Paragraph {
            id,
            text: String::new(),
        },
    };
    let active_bid = nb.active_block_id.get_untracked();
    nb.notes.update(|all| {
        if let Some(n) = all.iter_mut().find(|n| n.id == note_id) {
            if let Some(ref aid) = active_bid
                && let Some(idx) = n.payload.blocks.iter().position(|b| b.id() == aid)
            {
                let is_slash_para = matches!(
                    &n.payload.blocks[idx],
                    NoteBlock::Paragraph { text, .. } if text.trim() == "/"
                );
                if is_slash_para {
                    n.payload.blocks[idx] = blk;
                    if kind == "divider" {
                        let pid = format!("p_{}", Uuid::new_v4().simple());
                        n.payload.blocks.insert(
                            idx + 1,
                            NoteBlock::Paragraph {
                                id: pid.clone(),
                                text: String::new(),
                            },
                        );
                        focus_id = Some(pid);
                    }
                } else {
                    n.payload.blocks.insert(idx + 1, blk);
                    if kind == "divider" {
                        focus_id = n.payload.blocks[idx + 2..]
                            .iter()
                            .find(|b| is_focusable_notebook_block(b))
                            .map(|b| b.id().to_string());
                    }
                }
            } else {
                n.payload.blocks.push(blk);
            }
            n.updated_at = Utc::now();
        }
    });
    if let Some(fid) = focus_id {
        nb.set_pending_focus_block(fid);
    }
    nb.slash_popover_open.set(false);
    nb.bump_structure();
    schedule_note_save(store, note_id);
}

pub fn clear_slash_trigger_paragraph_if_active(store: ClientStore, note_id: Uuid) {
    let nb = store.notebook;
    let Some(aid) = nb.active_block_id.get_untracked() else {
        return;
    };
    let mut cleared = false;
    nb.notes.update(|all| {
        if let Some(n) = all.iter_mut().find(|n| n.id == note_id && !n.is_trashed())
            && let Some(NoteBlock::Paragraph { text, .. }) =
                n.payload.blocks.iter_mut().find(|b| b.id() == aid)
            && text.trim() == "/"
        {
            text.clear();
            n.updated_at = Utc::now();
            cleared = true;
        }
    });
    if cleared {
        nb.bump_structure();
        schedule_note_save(store, note_id);
    }
}

pub fn remove_block_from_note(store: ClientStore, note_id: Uuid, block_id: &str) {
    let nb = store.notebook;
    let bid = block_id.to_string();
    let mut removed_block: Option<NoteBlock> = None;
    let mut still_referenced_blobs = std::collections::HashSet::new();
    let mut next_focus: Option<String> = None;
    nb.notes.update(|all| {
        if let Some(n) = all.iter_mut().find(|n| n.id == note_id && !n.is_trashed())
            && let Some(idx) = n.payload.blocks.iter().position(|b| b.id() == bid)
        {
            removed_block = Some(n.payload.blocks.remove(idx));
            n.updated_at = Utc::now();
            let prev = n.payload.blocks[..idx]
                .iter()
                .rev()
                .find(|b| is_focusable_notebook_block(b))
                .map(|b| b.id().to_string());
            let after = n.payload.blocks[idx..]
                .iter()
                .find(|b| is_focusable_notebook_block(b))
                .map(|b| b.id().to_string());
            next_focus = prev.or(after).or_else(|| Some(NB_FOCUS_TITLE.to_string()));
            for b in &n.payload.blocks {
                if let NoteBlock::Images { items, .. } = b {
                    for im in items {
                        still_referenced_blobs.insert(im.blob_id);
                        if let Some(tid) = im.thumb_blob_id {
                            still_referenced_blobs.insert(tid);
                        }
                    }
                }
            }
        }
    });
    if let Some(removed) = removed_block {
        let mut to_delete_remote = Vec::new();
        if let NoteBlock::Images { items, .. } = removed {
            for im in items {
                nb.md_preserved_images.with(|map| {
                    map.remove(&im.id);
                    if !still_referenced_blobs.contains(&im.blob_id) {
                        map.remove(&im.blob_id.to_string());
                    }
                });
                let borrowed_from_other_note = im.owner_note_id.is_some_and(|oid| oid != note_id);
                if !still_referenced_blobs.contains(&im.blob_id) && !borrowed_from_other_note {
                    nb.decrypted_image_uris
                        .retain_with(|k, _| *k != im.blob_id, |_| {});
                    nb.full_image_uris
                        .retain_with(|k, _| *k != im.blob_id, |_| {});
                    to_delete_remote.push(im.blob_id);
                }
                if let Some(tid) = im.thumb_blob_id
                    && !still_referenced_blobs.contains(&tid)
                    && !borrowed_from_other_note
                {
                    nb.decrypted_image_uris
                        .retain_with(|k, _| *k != tid, |_| {});
                    to_delete_remote.push(tid);
                }
            }
        }
        if let Some(fid) = next_focus {
            nb.set_pending_focus_block(fid);
        }
        if !to_delete_remote.is_empty() && store.live_mode.get_untracked() {
            // Defer remote blob deletion until the note PATCH succeeds (H4).
            nb.pending_blob_deletes.with(|map| {
                let entry = map.entry(note_id).or_default();
                for bid in to_delete_remote {
                    if !entry.contains(&bid) {
                        entry.push(bid);
                    }
                }
            });
            persist_offline_queue(store, store.active_workspace_id.get_untracked());
        }
        nb.bump_structure();
        schedule_note_save(store, note_id);
    }
}

/// Pressing Enter in the document title moves focus straight into the first
/// focusable block (0ms zero-remount) or creates and auto-focuses an initial
/// paragraph if the note has none.
pub fn submit_title_enter(store: ClientStore, note_id: Uuid) {
    let nb = store.notebook;
    let Some(note) = nb.find_active_note(note_id) else {
        return;
    };
    if note.is_locked_hidden() {
        return;
    }
    if let Some(first) = note.payload.blocks.first()
        && is_focusable_notebook_block(first)
    {
        nb.request_focus_block(first.id().to_string());
        return;
    }
    let new_id = format!("p_{}", Uuid::new_v4().simple());
    nb.notes.update(|all| {
        if let Some(n) = all.iter_mut().find(|n| n.id == note_id && !n.is_trashed()) {
            n.payload.blocks.insert(
                0,
                NoteBlock::Paragraph {
                    id: new_id.clone(),
                    text: String::new(),
                },
            );
            n.updated_at = Utc::now();
        }
    });
    nb.set_pending_focus_block(new_id);
    nb.bump_structure();
    schedule_note_save(store, note_id);
}

/// Pressing Enter in a Heading persists its text, inserts a fresh paragraph
/// directly below it, and auto-focuses that paragraph.
pub fn submit_heading_enter(store: ClientStore, note_id: Uuid, block_id: &str, latest_text: &str) {
    let nb = store.notebook;
    let bid = block_id.to_string();
    let new_id = format!("p_{}", Uuid::new_v4().simple());
    let mut changed = false;
    nb.notes.update(|all| {
        if let Some(n) = all.iter_mut().find(|n| n.id == note_id && !n.is_trashed())
            && let Some(idx) = n.payload.blocks.iter().position(|b| b.id() == bid)
        {
            if let NoteBlock::Heading { text, .. } = &mut n.payload.blocks[idx] {
                *text = latest_text.to_string();
            }
            n.payload.blocks.insert(
                idx + 1,
                NoteBlock::Paragraph {
                    id: new_id.clone(),
                    text: String::new(),
                },
            );
            n.updated_at = Utc::now();
            changed = true;
        }
    });
    if changed {
        nb.set_pending_focus_block(new_id);
        nb.bump_structure();
        schedule_note_save(store, note_id);
    }
}

/// Pressing Enter in a Todo block:
/// - Non-empty todo: saves latest text, inserts a new unchecked Todo right
///   below, and auto-focuses the new Todo.
/// - Empty todo: exits checklist mode by converting it in-place into a
///   Paragraph and keeping focus right inside it.
pub fn submit_todo_enter(store: ClientStore, note_id: Uuid, block_id: &str, latest_text: &str) {
    let nb = store.notebook;
    let bid = block_id.to_string();
    let is_empty = latest_text.trim().is_empty();
    let mut focus_target: Option<String> = None;
    nb.notes.update(|all| {
        if let Some(n) = all.iter_mut().find(|n| n.id == note_id && !n.is_trashed())
            && let Some(idx) = n.payload.blocks.iter().position(|b| b.id() == bid)
        {
            if is_empty {
                let pid = format!("p_{}", Uuid::new_v4().simple());
                n.payload.blocks[idx] = NoteBlock::Paragraph {
                    id: pid.clone(),
                    text: String::new(),
                };
                focus_target = Some(pid);
            } else {
                if let NoteBlock::Todo { text, .. } = &mut n.payload.blocks[idx] {
                    *text = latest_text.to_string();
                }
                let new_id = format!("t_{}", Uuid::new_v4().simple());
                n.payload.blocks.insert(
                    idx + 1,
                    NoteBlock::Todo {
                        id: new_id.clone(),
                        done: false,
                        text: String::new(),
                    },
                );
                focus_target = Some(new_id);
            }
            n.updated_at = Utc::now();
        }
    });
    if let Some(fid) = focus_target {
        nb.set_pending_focus_block(fid);
        nb.bump_structure();
        schedule_note_save(store, note_id);
    }
}

/// Notion/Apple Notes Backspace behavior on an empty block:
/// - Empty Todo / Heading / Quote / Callout / Code converts in-place into a
///   plain Paragraph with caret preserved.
/// - Empty Paragraph removes itself (when other blocks exist) and moves caret
///   to the previous focusable block or the document Title.
pub fn handle_empty_block_backspace(store: ClientStore, note_id: Uuid, block_id: &str) {
    let nb = store.notebook;
    let bid = block_id.to_string();
    let mut mutated = false;
    let mut next_focus: Option<String> = None;
    let mut zero_remount_focus: Option<String> = None;

    nb.notes.update(|all| {
        if let Some(n) = all.iter_mut().find(|n| n.id == note_id && !n.is_trashed())
            && let Some(idx) = n.payload.blocks.iter().position(|b| b.id() == bid)
        {
            match &n.payload.blocks[idx] {
                NoteBlock::Paragraph { text, .. } if text.is_empty() => {
                    if n.payload.blocks.len() > 1 {
                        n.payload.blocks.remove(idx);
                        n.updated_at = Utc::now();
                        mutated = true;
                        let prev = n.payload.blocks[..idx]
                            .iter()
                            .rev()
                            .find(|b| is_focusable_notebook_block(b))
                            .map(|b| b.id().to_string());
                        let after = n.payload.blocks[idx..]
                            .iter()
                            .find(|b| is_focusable_notebook_block(b))
                            .map(|b| b.id().to_string());
                        next_focus = prev.or(after).or_else(|| Some(NB_FOCUS_TITLE.to_string()));
                    } else {
                        zero_remount_focus = Some(NB_FOCUS_TITLE.to_string());
                    }
                }
                NoteBlock::Todo { text, .. } | NoteBlock::Heading { text, .. }
                    if text.is_empty() =>
                {
                    let pid = format!("p_{}", Uuid::new_v4().simple());
                    n.payload.blocks[idx] = NoteBlock::Paragraph {
                        id: pid.clone(),
                        text: String::new(),
                    };
                    n.updated_at = Utc::now();
                    mutated = true;
                    next_focus = Some(pid);
                }
                NoteBlock::Quote {
                    text,
                    author,
                    channel_name,
                    ..
                } if text.is_empty()
                    && author.trim().is_empty()
                    && channel_name.trim().is_empty() =>
                {
                    let pid = format!("p_{}", Uuid::new_v4().simple());
                    n.payload.blocks[idx] = NoteBlock::Paragraph {
                        id: pid.clone(),
                        text: String::new(),
                    };
                    n.updated_at = Utc::now();
                    mutated = true;
                    next_focus = Some(pid);
                }
                NoteBlock::Callout { title, text, .. }
                    if title.trim().is_empty() && text.is_empty() =>
                {
                    let pid = format!("p_{}", Uuid::new_v4().simple());
                    n.payload.blocks[idx] = NoteBlock::Paragraph {
                        id: pid.clone(),
                        text: String::new(),
                    };
                    n.updated_at = Utc::now();
                    mutated = true;
                    next_focus = Some(pid);
                }
                NoteBlock::Code { code, .. } if code.is_empty() => {
                    let pid = format!("p_{}", Uuid::new_v4().simple());
                    n.payload.blocks[idx] = NoteBlock::Paragraph {
                        id: pid.clone(),
                        text: String::new(),
                    };
                    n.updated_at = Utc::now();
                    mutated = true;
                    next_focus = Some(pid);
                }
                _ => {}
            }
        }
    });

    if mutated {
        if let Some(fid) = next_focus {
            nb.set_pending_focus_block(fid);
        }
        nb.bump_structure();
        schedule_note_save(store, note_id);
    } else if let Some(fid) = zero_remount_focus {
        nb.request_focus_block(fid);
    }
}

/// Zero-remount ArrowUp / ArrowDown navigation across Title and editable blocks.
pub fn focus_adjacent_block(
    store: ClientStore,
    note_id: Uuid,
    from_block_id: Option<&str>,
    delta: i32,
) {
    let nb = store.notebook;
    let Some(note) = nb.find_active_note(note_id) else {
        return;
    };
    if note.is_locked_hidden() {
        return;
    }
    let focusable: Vec<&str> = note
        .payload
        .blocks
        .iter()
        .filter(|b| is_focusable_notebook_block(b))
        .map(NoteBlock::id)
        .collect();
    let target = match from_block_id {
        None => {
            if delta > 0 {
                focusable.first().map(|id| (*id).to_string())
            } else {
                None
            }
        }
        Some(bid) => {
            let pos = focusable.iter().position(|&id| id == bid);
            match pos {
                Some(0) if delta < 0 => Some(NB_FOCUS_TITLE.to_string()),
                Some(i) if delta < 0 => Some(focusable[i - 1].to_string()),
                Some(i) if delta > 0 && i + 1 < focusable.len() => {
                    Some(focusable[i + 1].to_string())
                }
                _ => None,
            }
        }
    };
    if let Some(fid) = target {
        nb.request_focus_block(fid);
    }
}

/// Notion / Apple Notes / Linear Docs open-canvas click-to-write behavior:
/// clicking anywhere in the open white area below the last block focuses the
/// existing trailing empty paragraph (zero remount) or appends a fresh empty
/// paragraph and focuses it immediately.
pub fn focus_or_append_trailing_paragraph(store: ClientStore, note_id: Uuid) {
    let nb = store.notebook;
    let Some(note) = nb.find_active_note(note_id) else {
        return;
    };
    if note.is_locked_hidden() {
        return;
    }
    if let Some(NoteBlock::Paragraph { id, text }) = note.payload.blocks.last()
        && text.trim().is_empty()
    {
        nb.request_focus_block(id.clone());
        return;
    }
    let new_id = format!("p_{}", Uuid::new_v4().simple());
    nb.notes.update(|all| {
        if let Some(n) = all.iter_mut().find(|n| n.id == note_id && !n.is_trashed()) {
            n.payload.blocks.push(NoteBlock::Paragraph {
                id: new_id.clone(),
                text: String::new(),
            });
            n.updated_at = Utc::now();
        }
    });
    nb.set_pending_focus_block(new_id);
    nb.bump_structure();
    schedule_note_save(store, note_id);
}

/// Inserts a fresh empty paragraph directly below `after_block_id` and focuses
/// it immediately (Notion-style per-block `+` action).
pub fn insert_paragraph_after_block(store: ClientStore, note_id: Uuid, after_block_id: &str) {
    let nb = store.notebook;
    let Some(note) = nb.find_active_note(note_id) else {
        return;
    };
    if note.is_locked_hidden() {
        return;
    }
    let after = after_block_id.to_string();
    let new_id = format!("p_{}", Uuid::new_v4().simple());
    nb.notes.update(|all| {
        if let Some(n) = all.iter_mut().find(|n| n.id == note_id && !n.is_trashed()) {
            let pos = n
                .payload
                .blocks
                .iter()
                .position(|b| b.id() == after)
                .map_or(n.payload.blocks.len(), |i| i + 1);
            n.payload.blocks.insert(
                pos,
                NoteBlock::Paragraph {
                    id: new_id.clone(),
                    text: String::new(),
                },
            );
            n.updated_at = Utc::now();
        }
    });
    nb.set_pending_focus_block(new_id);
    nb.bump_structure();
    schedule_note_save(store, note_id);
}

pub fn normalize_tag_token(raw: &str) -> Option<String> {
    let cleaned = raw.trim().trim_start_matches('#').trim();
    if cleaned.is_empty() {
        return None;
    }
    let capped: String = cleaned.chars().take(40).collect();
    let trimmed = capped.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(format!("#{trimmed}"))
    }
}

pub fn add_tag_to_note(store: ClientStore, note_id: Uuid, raw: &str) {
    let nb = store.notebook;
    let tokens: Vec<String> = raw
        .split([',', '，'])
        .filter_map(normalize_tag_token)
        .collect();
    if tokens.is_empty() {
        nb.tag_draft_input.set(String::new());
        return;
    }
    let mut changed = false;
    nb.notes.update(|all| {
        if let Some(n) = all.iter_mut().find(|n| n.id == note_id && !n.is_trashed()) {
            for tag in &tokens {
                if !n.payload.tags.iter().any(|t| t.eq_ignore_ascii_case(tag)) {
                    n.payload.tags.push(tag.clone());
                    n.updated_at = Utc::now();
                    changed = true;
                }
            }
        }
    });
    nb.tag_draft_input.set(String::new());
    let keep_editor_focus = nb.tag_editor_note_id.get_untracked() == Some(note_id);
    if changed {
        if keep_editor_focus {
            nb.set_pending_focus_block(NB_FOCUS_TAG_ADD.to_string());
        }
        nb.bump_structure();
        schedule_note_save(store, note_id);
    } else if keep_editor_focus {
        nb.request_focus_block(NB_FOCUS_TAG_ADD.to_string());
    }
}

pub fn commit_tag_draft_and_close(store: ClientStore, note_id: Uuid) {
    let nb = store.notebook;
    let draft = nb.tag_draft_input.get_untracked();
    nb.tag_editor_note_id.set(None);
    if draft.trim().is_empty() {
        nb.tag_draft_input.set(String::new());
    } else {
        add_tag_to_note(store, note_id, &draft);
    }
}

pub fn remove_tag_from_note(store: ClientStore, note_id: Uuid, tag: &str) {
    let nb = store.notebook;
    let target = tag.to_string();
    let mut changed = false;
    nb.notes.update(|all| {
        if let Some(n) = all.iter_mut().find(|n| n.id == note_id && !n.is_trashed()) {
            let before = n.payload.tags.len();
            n.payload.tags.retain(|t| !t.eq_ignore_ascii_case(&target));
            if n.payload.tags.len() != before {
                changed = true;
                n.updated_at = Utc::now();
            }
        }
    });
    if changed {
        if nb.tag_editor_note_id.get_untracked() == Some(note_id) {
            nb.set_pending_focus_block(NB_FOCUS_TAG_ADD.to_string());
        }
        nb.bump_structure();
        schedule_note_save(store, note_id);
    }
}

pub fn remove_last_tag_from_note(store: ClientStore, note_id: Uuid) {
    let last = store
        .notebook
        .find_any_note(note_id)
        .and_then(|n| n.payload.tags.last().cloned());
    if let Some(tag) = last {
        remove_tag_from_note(store, note_id, &tag);
    }
}

pub fn toggle_tag_on_note(store: ClientStore, note_id: Uuid, raw: &str) {
    let Some(tag) = normalize_tag_token(raw) else {
        return;
    };
    let already_applied = store
        .notebook
        .find_any_note(note_id)
        .is_some_and(|n| n.payload.tags.iter().any(|t| t.eq_ignore_ascii_case(&tag)));
    if already_applied {
        remove_tag_from_note(store, note_id, &tag);
    } else {
        add_tag_to_note(store, note_id, &tag);
    }
}

pub fn export_note_markdown(store: ClientStore, note_id: Uuid) {
    let nb = store.notebook;
    flush_markdown_source_if_active(store, Some(note_id));
    let Some(note) = nb.find_any_note(note_id) else {
        return;
    };
    if note.is_locked_hidden() {
        return;
    }
    let md = note.payload.export_to_markdown();
    let filename = format!(
        "{}.md",
        note.payload
            .title
            .chars()
            .map(
                |c| if matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') {
                    '-'
                } else {
                    c
                }
            )
            .collect::<String>()
            .trim()
    );
    let safe_name = if filename == ".md" {
        "oarchat-note.md".to_string()
    } else {
        filename
    };
    let bytes = md.into_bytes();
    spawn_app(async move {
        let saved = crate::live_api_ext::save_downloaded_bytes(
            store,
            safe_name,
            note_id,
            "text/markdown;charset=utf-8",
            bytes,
        )
        .await;
        if saved {
            store.show_toast(store.tr("notebookExportedToast"), OpsToastTone::Info);
        }
    });
}

/// Flushes any pending 80ms debounced `MarkdownSource` edits into `note_id`
/// synchronously BEFORE switching notes, changing mode, or inserting blocks.
pub fn flush_markdown_source_if_active(store: ClientStore, note_id: Option<Uuid>) {
    let nb = store.notebook;
    if nb.editor_mode.get_untracked() != NotebookEditorMode::MarkdownSource {
        return;
    }
    let Some(dirty_id) = nb.md_source_dirty_note.with(|slot| *slot) else {
        return;
    };
    if note_id.is_some_and(|expected| expected != dirty_id) {
        return;
    }
    nb.md_source_dirty_note.replace(None);
    let draft = nb.md_source_draft.get_untracked();
    if nb.notes.with_untracked(|all| {
        all.iter()
            .find(|n| n.id == dirty_id)
            .is_some_and(|n| !n.is_locked_hidden() && !n.is_trashed())
    }) {
        update_markdown_source_text(store, dirty_id, draft);
    }
}

/// Switches between Hybrid Live-Markdown Blocks, Pure Markdown Source Mode, and
/// Distraction-Free Read Preview while keeping encrypted images safely mapped
/// through opaque `e2ee://<item.id>` references.
pub fn set_notebook_editor_mode(store: ClientStore, note_id: Uuid, next_mode: NotebookEditorMode) {
    let nb = store.notebook;
    let prev = nb.editor_mode.get_untracked();
    if prev == next_mode {
        return;
    }
    if prev == NotebookEditorMode::MarkdownSource {
        // Flush any pending debounced markdown source edits synchronously before leaving source mode.
        flush_markdown_source_if_active(store, Some(note_id));
    }
    if next_mode == NotebookEditorMode::MarkdownSource
        && let Some(note) = nb.find_any_note(note_id)
    {
        nb.md_source_dirty_note.replace(None);
        if note.is_locked_hidden() {
            nb.md_source_draft.set(String::new());
        } else {
            nb.cache_note_markdown_assets_for(note_id, &note.payload);
            nb.md_source_draft.set(note.payload.to_editable_markdown());
            if !store.viewport.get_untracked().is_touch {
                nb.set_pending_focus_block(NB_FOCUS_MD_SOURCE.to_string());
            }
        }
    }
    batch(|| {
        nb.block_drop_target.set(None);
        nb.editor_mode.set(next_mode);
        nb.close_popovers();
        nb.bump_structure();
    });
}

/// Zero-remount live update from Pure Markdown Source Mode: parses Markdown
/// back into structured blocks preserving all encrypted image keys & blobs
/// (including across temporary Cut/Paste or mid-edit syntax breaks via
/// `md_preserved_images`), WITHOUT bumping `struct_rev` so the multiline source
/// input never loses focus.
pub fn update_markdown_source_text(store: ClientStore, note_id: Uuid, raw_md: String) {
    let nb = store.notebook;
    nb.md_source_debounce_gen.with(|g| *g = g.wrapping_add(1));
    nb.md_source_dirty_note.replace(None);
    nb.md_source_draft.set(raw_md.clone());
    let extra_imgs = nb.md_preserved_images.with(|m| m.clone());
    let extra_quotes = nb.md_preserved_quotes.with(|q| q.clone());
    nb.notes.update(|all| {
        if let Some(n) = all
            .iter_mut()
            .find(|n| n.id == note_id && !n.is_trashed() && !n.is_locked_hidden())
        {
            let parsed = NotePlaintextPayload::from_markdown_with_preserved(
                &raw_md,
                Some(&n.payload),
                &extra_imgs,
                &extra_quotes,
            );
            n.payload = parsed;
            n.updated_at = Utc::now();
        }
    });
    schedule_note_save(store, note_id);
}

/// 240Hz keystroke handler for Markdown Source Mode: updates `md_source_draft`
/// immediately and offloads Markdown parsing to a background task after 80ms so
/// typing never stalls the UI thread.
pub fn schedule_markdown_source_update(store: ClientStore, note_id: Uuid, raw_md: String) {
    let nb = store.notebook;
    nb.md_source_dirty_note.replace(Some(note_id));
    nb.md_source_draft.set(raw_md.clone());
    let md_gen = nb.md_source_debounce_gen.with(|g| {
        *g = g.wrapping_add(1);
        *g
    });
    let sgen = store.session_generation.get_untracked();
    let ws_id = store.active_workspace_id.get_untracked();
    spawn_app(async move {
        nsh_core::prelude::timer(std::time::Duration::from_millis(80)).await;
        if store.session_generation.get_untracked() != sgen
            || (!ws_id.is_nil() && store.active_workspace_id.get_untracked() != ws_id)
            || nb.md_source_debounce_gen.with(|g| *g) != md_gen
        {
            return;
        }
        let Some(existing_payload) = nb
            .find_active_note(note_id)
            .filter(|n| !n.is_locked_hidden())
            .map(|n| n.payload.clone())
        else {
            return;
        };
        let extra_imgs = nb.md_preserved_images.with(|m| m.clone());
        let extra_quotes = nb.md_preserved_quotes.with(|q| q.clone());
        let parsed = run_cpu_task(move || {
            NotePlaintextPayload::from_markdown_with_preserved(
                &raw_md,
                Some(&existing_payload),
                &extra_imgs,
                &extra_quotes,
            )
        })
        .await;
        if store.session_generation.get_untracked() != sgen
            || (!ws_id.is_nil() && store.active_workspace_id.get_untracked() != ws_id)
            || nb.md_source_debounce_gen.with(|g| *g) != md_gen
        {
            return;
        }
        nb.md_source_dirty_note.replace(None);
        nb.notes.update(|all| {
            if let Some(n) = all
                .iter_mut()
                .find(|n| n.id == note_id && !n.is_trashed() && !n.is_locked_hidden())
            {
                n.payload = parsed;
                n.updated_at = Utc::now();
            }
        });
        schedule_note_save(store, note_id);
    });
}

pub fn append_markdown_source_snippet(store: ClientStore, note_id: Uuid, snippet: &str) {
    let nb = store.notebook;
    let cur = nb.md_source_draft.get_untracked();
    let sep = if cur.is_empty() || cur.ends_with('\n') {
        ""
    } else {
        "\n\n"
    };
    let next = format!("{cur}{sep}{snippet}");
    update_markdown_source_text(store, note_id, next);
}

/// Applies Typora/Linear-style Live Markdown block auto-conversion in place
/// (`# `, `## `, `- [ ] `, `> `, `>! `, `` ``` ``, `---`).
pub fn apply_live_markdown_transform(
    store: ClientStore,
    note_id: Uuid,
    block_id: &str,
    transform: LiveMarkdownTransform,
) {
    let nb = store.notebook;
    let bid = block_id.to_string();
    let mut focus_target: Option<String> = None;
    let mut changed = false;
    nb.notes.update(|all| {
        if let Some(n) = all.iter_mut().find(|n| n.id == note_id && !n.is_trashed())
            && let Some(idx) = n.payload.blocks.iter().position(|b| b.id() == bid)
        {
            let new_id = format!("b_{}", Uuid::new_v4().simple());
            let mut extra_para_id: Option<String> = None;
            let replacement = match transform {
                LiveMarkdownTransform::Heading { level, text } => NoteBlock::Heading {
                    id: new_id.clone(),
                    level,
                    text,
                },
                LiveMarkdownTransform::Todo { done, text } => NoteBlock::Todo {
                    id: new_id.clone(),
                    done,
                    text,
                },
                LiveMarkdownTransform::Quote { text } => NoteBlock::Quote {
                    id: new_id.clone(),
                    author: String::new(),
                    channel_name: String::new(),
                    channel_id: None,
                    message_id: None,
                    time_label: String::new(),
                    text,
                },
                LiveMarkdownTransform::Callout { text } => NoteBlock::Callout {
                    id: new_id.clone(),
                    tone: "info".into(),
                    title: String::new(),
                    text,
                },
                LiveMarkdownTransform::Code { lang } => NoteBlock::Code {
                    id: new_id.clone(),
                    lang,
                    code: String::new(),
                },
                LiveMarkdownTransform::Divider => {
                    extra_para_id = Some(format!("p_{}", Uuid::new_v4().simple()));
                    NoteBlock::Divider { id: new_id.clone() }
                }
            };
            n.payload.blocks[idx] = replacement;
            if let Some(pid) = extra_para_id {
                focus_target = Some(pid.clone());
                n.payload.blocks.insert(
                    idx + 1,
                    NoteBlock::Paragraph {
                        id: pid,
                        text: String::new(),
                    },
                );
            } else {
                focus_target = Some(new_id);
            }
            n.updated_at = Utc::now();
            changed = true;
        }
    });
    if changed {
        if let Some(fid) = focus_target {
            nb.set_pending_focus_block(fid);
        }
        nb.bump_structure();
        schedule_note_save(store, note_id);
    }
}

/// Opens the native file picker to import a local `.md` / `.markdown` / `.txt`
/// file directly into a new End-to-End Encrypted Notebook note.
pub fn pick_and_import_markdown_file(store: ClientStore) {
    use crate::state::{
        MAX_NOTEBOOK_MD_IMPORT_BYTES, RejectedUploadFile, UploadQuotaBlockReason as QReason,
        UploadQuotaSource as QSource,
    };
    let nb = store.notebook;
    if !nb.is_unlocked_untracked() {
        store.show_toast(store.tr("notebookUnlockPrompt"), OpsToastTone::Info);
        return;
    }
    if store.live_mode.get_untracked()
        && let Some(q) = store.workspace_storage_quota_snapshot_untracked()
    {
        if q.is_frozen {
            store.present_upload_quota_blocked(
                QSource::NotebookMarkdown,
                QReason::WorkspaceFrozen,
                Vec::new(),
                0,
                MAX_NOTEBOOK_MD_IMPORT_BYTES,
                None,
            );
            return;
        }
        if q.quota_bytes > 0 && q.remaining_bytes == 0 {
            store.present_upload_quota_blocked(
                QSource::NotebookMarkdown,
                QReason::WorkspaceStorageExceeded,
                Vec::new(),
                0,
                MAX_NOTEBOOK_MD_IMPORT_BYTES,
                None,
            );
            return;
        }
    }
    let Some(picker_guard) = store.try_acquire_native_picker_guard() else {
        return;
    };
    nsh_core::prelude::dismiss_keyboard();
    let sgen = store.session_generation.get_untracked();
    let ws_id = store.active_workspace_id.get_untracked();
    let req =
        nsh_core::picker::FilePickRequest::new(false, 1).max_size(MAX_NOTEBOOK_MD_IMPORT_BYTES);
    let pick_handle = crate::media_staging::GuardedFilePick::start(req);
    spawn_app(async move {
        let picked = pick_handle.finish().await;
        drop(picker_guard);
        if store.session_generation.get_untracked() != sgen
            || store.active_workspace_id.get_untracked() != ws_id
            || !nb.is_unlocked_untracked()
        {
            return;
        }
        for f in picked {
            if f.status == nsh_core::picker::PickedStatus::TooLarge {
                store.present_upload_quota_blocked(
                    QSource::NotebookMarkdown,
                    QReason::SingleFileLimitExceeded,
                    vec![RejectedUploadFile {
                        name: f.name,
                        size_bytes: (f.len > 0).then_some(f.len),
                        reason: QReason::SingleFileLimitExceeded,
                    }],
                    0,
                    MAX_NOTEBOOK_MD_IMPORT_BYTES,
                    (f.len > 0).then_some(f.len),
                );
                break;
            }
            if f.status == nsh_core::picker::PickedStatus::Read
                && !f.data.bytes().is_empty()
                && is_markdown_import_file(&f.name, &f.mime)
                && !f.data.bytes().contains(&0)
            {
                let raw_bytes = f.data.bytes().to_vec();
                let sz = raw_bytes.len() as u64;
                if sz > MAX_NOTEBOOK_MD_IMPORT_BYTES {
                    store.present_upload_quota_blocked(
                        QSource::NotebookMarkdown,
                        QReason::SingleFileLimitExceeded,
                        vec![RejectedUploadFile {
                            name: f.name,
                            size_bytes: Some(sz),
                            reason: QReason::SingleFileLimitExceeded,
                        }],
                        0,
                        MAX_NOTEBOOK_MD_IMPORT_BYTES,
                        Some(sz),
                    );
                    break;
                }
                if store.live_mode.get_untracked()
                    && let Some(q) = store.workspace_storage_quota_snapshot_untracked()
                    && q.quota_bytes > 0
                    && sz > q.remaining_bytes
                {
                    store.present_upload_quota_blocked(
                        QSource::NotebookMarkdown,
                        QReason::WorkspaceStorageExceeded,
                        vec![RejectedUploadFile {
                            name: f.name,
                            size_bytes: Some(sz),
                            reason: QReason::WorkspaceStorageExceeded,
                        }],
                        0,
                        MAX_NOTEBOOK_MD_IMPORT_BYTES,
                        Some(sz),
                    );
                    break;
                }
                let name = f.name;
                let text =
                    run_cpu_task(move || String::from_utf8_lossy(&raw_bytes).into_owned()).await;
                if store.session_generation.get_untracked() != sgen
                    || store.active_workspace_id.get_untracked() != ws_id
                    || !nb.is_unlocked_untracked()
                {
                    return;
                }
                import_markdown_text_as_note(store, &name, &text);
                break;
            }
        }
    });
}

/// Creates a brand-new encrypted note from standard Markdown text off the
/// Engine/UI thread (Markdown parsing + XChaCha20-Poly1305 encryption run in
/// `run_cpu_task`), indexing it in `:memory:` FTS5 and syncing ciphertext.
pub fn import_markdown_text_as_note(store: ClientStore, filename: &str, md_text: &str) {
    let nb = store.notebook;
    if !nb.is_unlocked_untracked() {
        store.show_toast(store.tr("notebookUnlockPrompt"), OpsToastTone::Info);
        return;
    }
    let Some(secrets) = nb.secrets.with(|s| s.clone()) else {
        return;
    };
    flush_markdown_source_if_active(store, nb.active_note_id.get_untracked());

    let ws_id = store.active_workspace_id.get_untracked();
    let owner_id = notebook_owner_uid(store);
    let sgen = store.session_generation.get_untracked();
    let note_id = Uuid::new_v4();
    let initial_folder_id = nb.mobile_active_folder_id.get_untracked().or_else(|| {
        match nb.scope_filter.get_untracked() {
            NotebookScopeFilter::Folder(fid) => Some(fid),
            _ => None,
        }
    });
    let fallback_title = store.tr("notebookUntitled");
    let filename_owned = filename.to_string();
    let md_owned = md_text.to_string();
    let live = store.live_mode.get_untracked();

    nb.sync_status.set(NotebookSyncStatus::Syncing);
    spawn_app(async move {
        let parsed_and_enc = run_cpu_task(move || {
            let mut payload =
                NotePlaintextPayload::from_markdown_preserving_images(&md_owned, None);
            if payload.title.trim().is_empty() {
                let fallback = filename_owned
                    .trim()
                    .trim_end_matches(".markdown")
                    .trim_end_matches(".md")
                    .trim_end_matches(".txt")
                    .trim();
                payload.title = if fallback.is_empty() {
                    fallback_title
                } else {
                    fallback.to_string()
                };
            }
            let dek = notebook_crypto::generate_note_dek().ok()?;
            let nctx = NoteCryptoContext {
                workspace_id: ws_id,
                note_id,
                owner_id,
                scope: "private",
                channel_id: None,
                key_epoch: 1,
                is_locked: false,
            };
            let enc =
                notebook_crypto::encrypt_note_payload_with_dek(&payload, dek, &nctx, &secrets, &[])
                    .ok()?;
            Some((payload, dek, enc))
        })
        .await;

        if store.session_generation.get_untracked() != sgen
            || (!ws_id.is_nil() && store.active_workspace_id.get_untracked() != ws_id)
            || nb.secrets.with(|s| s.is_none())
        {
            return;
        }
        let Some((payload, dek, enc)) = parsed_and_enc else {
            nb.sync_status.set(NotebookSyncStatus::Synced);
            return;
        };

        // If the target folder was deleted (or deletion is pending/in-flight)
        // while Markdown was being parsed/encrypted, clear `initial_folder_id`
        // to Unfiled so the imported note never stalls waiting on a deleted folder (W3-F7).
        let mut initial_folder_id = initial_folder_id;
        if let Some(fid) = initial_folder_id {
            let folder_deleted_or_missing = nb.pending_folder_deletes.with(|s| s.contains(&fid))
                || nb.in_flight_folder_deletes.with(|m| m.contains_key(&fid))
                || (!nb
                    .folders
                    .with_untracked(|all| all.iter().any(|f| f.id == fid))
                    && !nb.pending_folder_creates.with(|s| s.contains(&fid))
                    && !nb.in_flight_folder_ops.with(|m| m.contains_key(&fid)));
            if folder_deleted_or_missing {
                initial_folder_id = None;
            }
        }

        let now = Utc::now();
        let local_dto = NotebookNoteDto {
            id: note_id,
            workspace_id: ws_id,
            owner_id,
            scope: "private".to_string(),
            channel_id: None,
            archived_channel_id: None,
            folder_id: initial_folder_id,
            is_pinned: false,
            is_starred: false,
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
        if live {
            crate::local_cache::upsert_notebook_notes_async(vec![local_dto]);
        }
        let note = DecryptedNotebookNote {
            id: note_id,
            workspace_id: ws_id,
            owner_id,
            scope: "private".to_string(),
            channel_id: None,
            archived_channel_id: None,
            folder_id: initial_folder_id,
            is_pinned: false,
            is_starred: false,
            is_locked: false,
            unlocked_in_session: false,
            key_epoch: 1,
            version: 1,
            trashed_at: None,
            created_at: now,
            updated_at: now,
            member_count: 1,
            payload: payload.clone(),
            dek: Some(dek),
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
            nb.editor_mode.set(NotebookEditorMode::RichBlocks);
            nb.md_source_dirty_note.replace(None);
            nb.mobile_detail_open.set(true);
            nb.mobile_editing.set(false);
            nb.sync_status.set(NotebookSyncStatus::Syncing);
            nb.bump_structure();
        });
        nb.index_decrypted_note_async(&note);
        store.show_toast(store.tr("notebookImportedToast"), OpsToastTone::Success);

        if !live {
            nb.sync_status.set(NotebookSyncStatus::Synced);
            return;
        }
        let folder_in_flight = initial_folder_id
            .is_some_and(|fid| nb.in_flight_folder_ops.with(|m| m.contains_key(&fid)));
        let waiting_on_folder = initial_folder_id.is_some_and(|fid| {
            nb.pending_folder_creates.with(|s| s.contains(&fid)) || folder_in_flight
        });
        if !has_live_session(store) || waiting_on_folder {
            nb.pending_offline_creates.with(|s| {
                s.insert(note_id);
            });
            persist_offline_queue(store, ws_id);
            nb.sync_status
                .set(if has_live_session(store) && folder_in_flight {
                    NotebookSyncStatus::Syncing
                } else {
                    NotebookSyncStatus::OfflineSaved
                });
            return;
        }
        nb.in_flight_creates.with(|s| {
            s.insert(note_id);
        });
        let req = CreateNotebookNoteRequest {
            id: Some(note_id),
            scope: "private".to_string(),
            channel_id: None,
            folder_id: initial_folder_id,
            is_pinned: false,
            is_starred: false,
            is_locked: false,
            key_epoch: 1,
            cipher_alg: notebook_crypto::NOTEBOOK_CIPHER_ALG.to_string(),
            ciphertext_b64: enc.ciphertext_b64.clone(),
            ciphertext_nonce_b64: enc.ciphertext_nonce_b64.clone(),
            envelopes: enc.envelopes.clone(),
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
                        n.updated_at = saved.updated_at;
                    }
                });
                let needs_followup = nb.pending_save_after_create.with(|s| s.remove(&note_id));
                if needs_followup {
                    nb.raw_encrypted_notes.with(|all| {
                        if let Some(slot) = all.iter_mut().find(|n| n.id == note_id) {
                            slot.version = saved.version;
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
                // Mirror `create_encrypted_note_with_target` (#003): retain in
                // offline creates while parent folder is still creating, else
                // fall back to Unfiled and retry cleanly.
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
                    let mut updated_note = None;
                    nb.notes.update(|all| {
                        if let Some(n) = all.iter_mut().find(|n| n.id == note_id) {
                            n.folder_id = None;
                            updated_note = Some(n.clone());
                        }
                    });
                    nb.raw_encrypted_notes.with(|all| {
                        if let Some(n) = all.iter_mut().find(|n| n.id == note_id) {
                            n.folder_id = None;
                        }
                    });
                    nb.bump_structure();
                    if let Some(ref updated) = updated_note {
                        nb.index_decrypted_note_async(updated);
                    }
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
                // Non-transient server rejection: remove ghost note and inform user (#003).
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

/* =========================================================================
CONTEXT MENU, SELECTION, BLOCK TRANSFORMATION & CLIPBOARD ACTIONS
========================================================================= */

/// Safely converts a UTF-16 offset range `(start, end)` into valid UTF-8 byte
/// indices within `text`, clamping out-of-range offsets without panicking.
pub fn utf16_range_to_byte_range(text: &str, start: u32, end: u32) -> (usize, usize) {
    let (u_start, u_end) = if start <= end {
        (start, end)
    } else {
        (end, start)
    };
    let mut b_start = None;
    let mut b_end = None;
    let mut u16_pos: u32 = 0;
    for (byte_idx, ch) in text.char_indices() {
        if b_start.is_none() && u16_pos >= u_start {
            b_start = Some(byte_idx);
        }
        if b_end.is_none() && u16_pos >= u_end {
            b_end = Some(byte_idx);
        }
        u16_pos = u16_pos.saturating_add(ch.len_utf16() as u32);
    }
    let bs = b_start.unwrap_or(text.len());
    let be = b_end.unwrap_or(text.len()).max(bs);
    (bs, be)
}

/// Returns the exact editable body slice tracked by `block_selections` and
/// `mutate_block_editable_text` (notably `Callout.text` only, without the
/// separate `Callout.title` input prefix, #044).
pub fn block_editable_text(block: &NoteBlock) -> Option<&str> {
    match block {
        NoteBlock::Heading { text, .. }
        | NoteBlock::Paragraph { text, .. }
        | NoteBlock::Todo { text, .. }
        | NoteBlock::Callout { text, .. }
        | NoteBlock::Quote { text, .. } => Some(text.as_str()),
        NoteBlock::Code { code, .. } => Some(code.as_str()),
        NoteBlock::Images { .. } | NoteBlock::Divider { .. } | NoteBlock::Unknown(_) => None,
    }
}

/// Extracts full display plain text from a `NoteBlock` (for whole-block copy/convert).
pub fn block_plain_text(block: &NoteBlock) -> Option<String> {
    match block {
        NoteBlock::Heading { text, .. }
        | NoteBlock::Paragraph { text, .. }
        | NoteBlock::Todo { text, .. }
        | NoteBlock::Quote { text, .. } => Some(text.clone()),
        NoteBlock::Callout { title, text, .. } => {
            if title.trim().is_empty() {
                Some(text.clone())
            } else if text.trim().is_empty() {
                Some(title.clone())
            } else {
                Some(format!("{title}\n{text}"))
            }
        }
        NoteBlock::Code { code, .. } => Some(code.clone()),
        NoteBlock::Images { .. } | NoteBlock::Divider { .. } | NoteBlock::Unknown(_) => None,
    }
}

/// Renders a single block into Markdown for "Copy as Markdown".
pub fn block_markdown_text(block: &NoteBlock) -> String {
    match block {
        NoteBlock::Heading { level, text, .. } => {
            format!("{} {text}", "#".repeat((*level).clamp(1, 6) as usize))
        }
        NoteBlock::Paragraph { text, .. } => text.clone(),
        NoteBlock::Todo { done, text, .. } => {
            if *done {
                format!("- [x] {text}")
            } else {
                format!("- [ ] {text}")
            }
        }
        NoteBlock::Callout { title, text, .. } => {
            if title.trim().is_empty() {
                format!(">! {text}")
            } else {
                format!(">! **{title}**\n> {text}")
            }
        }
        NoteBlock::Code { lang, code, .. } => format!("```{lang}\n{code}\n```"),
        NoteBlock::Quote { text, .. } => text
            .lines()
            .map(|l| format!("> {l}"))
            .collect::<Vec<_>>()
            .join("\n"),
        NoteBlock::Images { items, .. } => items
            .iter()
            .map(|im| format!("![{}](e2ee://{})", im.caption, im.id))
            .collect::<Vec<_>>()
            .join("\n"),
        NoteBlock::Divider { .. } => "---".to_string(),
        NoteBlock::Unknown(_) => String::new(),
    }
}

/// Merges any fresh macOS native `NSTextView` selection snapshot with NSH's
/// tracked `.on_selection_change` range for `block_id`.
pub fn resolve_block_selection(
    nb: NotebookClientState,
    note_id: Uuid,
    block_id: &str,
) -> (u32, u32, String) {
    let full = nb
        .find_any_note(note_id)
        .and_then(|n| {
            n.payload
                .blocks
                .iter()
                .find(|b| b.id() == block_id)
                .and_then(|b| block_editable_text(b).map(str::to_string))
        })
        .unwrap_or_default();
    resolve_field_selection(nb, block_id, &full)
}

pub fn resolve_field_selection(
    nb: NotebookClientState,
    key: &str,
    full_text: &str,
) -> (u32, u32, String) {
    let expected_field = match key {
        NB_FOCUS_TITLE => Some("nb-doc-title-input"),
        NB_FOCUS_MD_SOURCE => Some("nb-md-source-input"),
        NB_FOCUS_TAG_ADD => Some("nb-tag-add-input"),
        NB_FOCUS_QUICK_TODO => Some("nb-rnb-quick-todo"),
        "__nb_search__" => Some("notebook-search-input"),
        other => Some(other),
    };
    let (start, end, native_text) = if let Some(nat) =
        oarchat_nshm::take_recent_notebook_native_selection_for(expected_field)
    {
        nb.record_selection(key, nat.start, nat.end);
        (nat.start, nat.end, Some(nat.text))
    } else {
        let (s, e) = nb.selection_for(key);
        (s, e, None)
    };
    if end > start {
        if let Some(nt) = native_text
            && !nt.is_empty()
        {
            return (start, end, nt);
        }
        let (bs, be) = utf16_range_to_byte_range(full_text, start, end);
        return (start, end, full_text[bs..be].to_string());
    }
    (start, end, String::new())
}

pub(super) fn block_kind_short_i18n_key(kind: &str) -> &'static str {
    match kind {
        "h2" | "heading" => "notebookCtxTurnHeadingShort",
        "todo" => "notebookCtxTurnTodoShort",
        "quote" => "notebookCtxTurnQuoteShort",
        "callout" => "notebookCtxTurnCalloutShort",
        "code" => "notebookCtxTurnCodeShort",
        _ => "notebookCtxTurnParagraphShort",
    }
}

pub fn block_kind_tag(block: &NoteBlock) -> &'static str {
    match block {
        NoteBlock::Heading { .. } => "h2",
        NoteBlock::Paragraph { .. } => "paragraph",
        NoteBlock::Todo { .. } => "todo",
        NoteBlock::Quote { .. } => "quote",
        NoteBlock::Callout { .. } => "callout",
        NoteBlock::Code { .. } => "code",
        NoteBlock::Images { .. } => "images",
        NoteBlock::Divider { .. } => "divider",
        NoteBlock::Unknown(_) => "unknown",
    }
}

/// Converts a block in-place to `target_kind` (`paragraph` / `h2` / `todo` /
/// `quote` / `callout` / `code`), preserving its text and restoring focus.
pub fn convert_block_kind(store: ClientStore, note_id: Uuid, block_id: &str, target_kind: &str) {
    let nb = store.notebook;
    let bid = block_id.to_string();
    let mut new_focus: Option<String> = None;
    let mut changed = false;
    nb.notes.update(|all| {
        if let Some(n) = all.iter_mut().find(|n| n.id == note_id && !n.is_trashed())
            && let Some(idx) = n.payload.blocks.iter().position(|b| b.id() == bid)
        {
            if block_kind_tag(&n.payload.blocks[idx]) == target_kind {
                return;
            }
            let Some(preserved) = block_plain_text(&n.payload.blocks[idx]) else {
                return;
            };
            let new_id = format!("b_{}", Uuid::new_v4().simple());
            let next_block = match target_kind {
                "h2" | "heading" => NoteBlock::Heading {
                    id: new_id.clone(),
                    level: 2,
                    text: preserved.replace('\n', " "),
                },
                "todo" => NoteBlock::Todo {
                    id: new_id.clone(),
                    done: false,
                    text: preserved.replace('\n', " "),
                },
                "quote" => NoteBlock::Quote {
                    id: new_id.clone(),
                    author: String::new(),
                    channel_name: String::new(),
                    channel_id: None,
                    message_id: None,
                    time_label: String::new(),
                    text: preserved,
                },
                "callout" => NoteBlock::Callout {
                    id: new_id.clone(),
                    tone: "info".to_string(),
                    title: String::new(),
                    text: preserved,
                },
                "code" => NoteBlock::Code {
                    id: new_id.clone(),
                    lang: "Rust".to_string(),
                    code: preserved,
                },
                _ => NoteBlock::Paragraph {
                    id: new_id.clone(),
                    text: preserved,
                },
            };
            n.payload.blocks[idx] = next_block;
            n.updated_at = Utc::now();
            new_focus = Some(new_id);
            changed = true;
        }
    });
    if changed {
        if let Some(fid) = new_focus {
            nb.set_pending_focus_block(fid);
        }
        nb.mobile_selection.set(None);
        nb.bump_structure();
        schedule_note_save(store, note_id);
        let kind_label = store.tr(block_kind_short_i18n_key(target_kind));
        store.show_toast(
            store.tr_args("notebookCtxConvertedToast", &[("kind", &kind_label)]),
            OpsToastTone::Success,
        );
    }
}

/// Duplicates a block directly below itself with a fresh ID (`⌘D`).
pub fn duplicate_block(store: ClientStore, note_id: Uuid, block_id: &str) {
    let nb = store.notebook;
    let bid = block_id.to_string();
    let mut focus_id: Option<String> = None;
    let mut duplicated = false;
    nb.notes.update(|all| {
        if let Some(n) = all.iter_mut().find(|n| n.id == note_id && !n.is_trashed())
            && let Some(idx) = n.payload.blocks.iter().position(|b| b.id() == bid)
        {
            let new_id = format!("b_{}", Uuid::new_v4().simple());
            let mut cloned = n.payload.blocks[idx].clone();
            match &mut cloned {
                NoteBlock::Heading { id, .. }
                | NoteBlock::Paragraph { id, .. }
                | NoteBlock::Todo { id, .. }
                | NoteBlock::Callout { id, .. }
                | NoteBlock::Code { id, .. }
                | NoteBlock::Quote { id, .. }
                | NoteBlock::Divider { id } => *id = new_id.clone(),
                NoteBlock::Images { id, items, .. } => {
                    *id = new_id.clone();
                    for im in items.iter_mut() {
                        im.id = format!("im_{}", Uuid::new_v4().simple());
                    }
                }
                NoteBlock::Unknown(raw) => {
                    if let Some(obj) = raw.as_object_mut() {
                        obj.insert("id".to_string(), serde_json::Value::String(new_id.clone()));
                    }
                }
            }
            if is_focusable_notebook_block(&cloned) {
                focus_id = Some(new_id);
            }
            n.payload.blocks.insert(idx + 1, cloned);
            n.updated_at = Utc::now();
            duplicated = true;
        }
    });
    if duplicated {
        if let Some(fid) = focus_id {
            nb.set_pending_focus_block(fid);
        }
        nb.bump_structure();
        schedule_note_save(store, note_id);
        store.show_toast(store.tr("notebookCtxDuplicatedToast"), OpsToastTone::Info);
    }
}

/// Moves a block up (`delta < 0`) or down (`delta > 0`) by one position.
pub fn move_block(store: ClientStore, note_id: Uuid, block_id: &str, delta: isize) {
    let nb = store.notebook;
    let bid = block_id.to_string();
    let mut moved = false;
    nb.notes.update(|all| {
        if let Some(n) = all.iter_mut().find(|n| n.id == note_id && !n.is_trashed())
            && let Some(idx) = n.payload.blocks.iter().position(|b| b.id() == bid)
        {
            let target = idx as isize + delta;
            if target >= 0 && (target as usize) < n.payload.blocks.len() {
                let item = n.payload.blocks.remove(idx);
                n.payload.blocks.insert(target as usize, item);
                n.updated_at = Utc::now();
                moved = true;
            }
        }
    });
    if moved {
        nb.set_pending_focus_block(block_id.to_string());
        nb.bump_structure();
        schedule_note_save(store, note_id);
    }
}

/// Moves `block_id` into `raw_slot` (where `0` inserts before the first block
/// and `blocks.len()` inserts after the last block). Returns `false` for no-op
/// drops (`raw_slot == src_idx || raw_slot == src_idx + 1`) so unnecessary
/// remounts and saves never occur.
pub fn move_block_to_slot(
    store: ClientStore,
    note_id: Uuid,
    block_id: &str,
    raw_slot: usize,
) -> bool {
    let nb = store.notebook;
    let bid = block_id.to_string();
    let mut moved = false;
    let mut keep_focus = false;
    nb.notes.update(|all| {
        if let Some(n) = all.iter_mut().find(|n| n.id == note_id && !n.is_trashed())
            && let Some(src_idx) = n.payload.blocks.iter().position(|b| b.id() == bid)
        {
            let len = n.payload.blocks.len();
            let clamped = raw_slot.min(len);
            if clamped == src_idx || clamped == src_idx + 1 {
                return;
            }
            let item = n.payload.blocks.remove(src_idx);
            let dest_idx = if clamped > src_idx {
                clamped - 1
            } else {
                clamped
            }
            .min(n.payload.blocks.len());
            keep_focus = is_focusable_notebook_block(&item);
            n.payload.blocks.insert(dest_idx, item);
            n.updated_at = Utc::now();
            moved = true;
        }
    });
    if moved {
        if keep_focus && !nb.mobile_reordering.get_untracked() {
            nb.set_pending_focus_block(block_id.to_string());
        }
        nb.bump_structure();
        schedule_note_save(store, note_id);
    }
    moved
}

/// Computes the target insertion slot (`0..=block_ids.len()`) during mobile
/// touch-drag reordering given the dragged block's center Y coordinate and the
/// measured `(origin_y, height)` rects of all blocks.
pub fn compute_mobile_reorder_slot(
    block_ids: &[String],
    rects: &std::collections::HashMap<String, (f32, f32)>,
    drag_center_y: f32,
) -> usize {
    for (idx, id) in block_ids.iter().enumerate() {
        if let Some(&(y, h)) = rects.get(id)
            && drag_center_y < y + h * 0.5
        {
            return idx;
        }
    }
    block_ids.len()
}

pub(super) fn mutate_block_editable_text(
    block: &mut NoteBlock,
    f: impl FnOnce(&mut String),
) -> bool {
    match block {
        NoteBlock::Heading { text, .. }
        | NoteBlock::Paragraph { text, .. }
        | NoteBlock::Todo { text, .. }
        | NoteBlock::Callout { text, .. }
        | NoteBlock::Quote { text, .. } => {
            f(text);
            true
        }
        NoteBlock::Code { code, .. } => {
            f(code);
            true
        }
        NoteBlock::Images { .. } | NoteBlock::Divider { .. } | NoteBlock::Unknown(_) => false,
    }
}

pub(super) fn write_clipboard_with_toast(
    store: ClientStore,
    text: String,
    toast_key: &'static str,
) {
    if text.is_empty() {
        return;
    }
    spawn_app(async move {
        if matches!(
            nsh_core::prelude::set_clipboard_text(text).await,
            nsh_core::element::ClipboardWrite::Failed
        ) {
            store.show_toast(store.tr("copyFailedToast"), OpsToastTone::Error);
        } else {
            store.show_toast(store.tr(toast_key), OpsToastTone::Success);
        }
    });
}

/// Copies the selected substring (if `sel_end > sel_start`) or the full block text
/// (as Markdown when `as_markdown == true`).
pub fn copy_block_or_selection(
    store: ClientStore,
    note_id: Uuid,
    block_id: &str,
    sel_start: u32,
    sel_end: u32,
    as_markdown: bool,
) {
    let nb = store.notebook;
    let Some(note) = nb.find_any_note(note_id) else {
        return;
    };
    let Some(blk) = note.payload.blocks.iter().find(|b| b.id() == block_id) else {
        return;
    };
    let text = if sel_end > sel_start
        && let Some(full) = block_editable_text(blk)
    {
        let (bs, be) = utf16_range_to_byte_range(full, sel_start, sel_end);
        full[bs..be].to_string()
    } else if as_markdown {
        block_markdown_text(blk)
    } else {
        block_plain_text(blk).unwrap_or_default()
    };
    if !text.is_empty() {
        write_clipboard_with_toast(store, text, "toastCopiedClipboard");
    }
}

/// Cuts the selected substring (or the full block text when no selection is active).
pub fn cut_block_or_selection(
    store: ClientStore,
    note_id: Uuid,
    block_id: &str,
    sel_start: u32,
    sel_end: u32,
) {
    let nb = store.notebook;
    let bid = block_id.to_string();
    let mut cut_str = String::new();
    let mut mutated = false;
    nb.notes.update(|all| {
        if let Some(n) = all.iter_mut().find(|n| n.id == note_id && !n.is_trashed())
            && let Some(blk) = n.payload.blocks.iter_mut().find(|b| b.id() == bid)
        {
            mutated = mutate_block_editable_text(blk, |s| {
                if sel_end > sel_start {
                    let (bs, be) = utf16_range_to_byte_range(s, sel_start, sel_end);
                    cut_str = s[bs..be].to_string();
                    s.replace_range(bs..be, "");
                } else {
                    cut_str = std::mem::take(s);
                }
            });
            if mutated && !cut_str.is_empty() {
                n.updated_at = Utc::now();
            }
        }
    });
    if mutated && !cut_str.is_empty() {
        nb.record_selection(block_id, sel_start, sel_start);
        nb.mobile_selection.set(None);
        nb.set_pending_focus_block(block_id.to_string());
        nb.bump_structure();
        schedule_note_save(store, note_id);
        write_clipboard_with_toast(store, cut_str, "notebookCtxCutToast");
    }
}

/// Normalizes pasted text when "Paste as Plain Text" is requested (flattens
/// rich control chars / tabs / CRLF into clean single-spacing or clean newlines).
pub fn normalize_plain_paste(raw: &str, single_line: bool) -> String {
    let norm = raw.replace("\r\n", "\n").replace('\r', "\n");
    if single_line {
        norm.lines()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .collect::<Vec<_>>()
            .join(" ")
    } else {
        norm.chars()
            .filter(|&c| c == '\n' || !c.is_control())
            .collect()
    }
}

/// Pastes text from the system clipboard into `block_id` at `(sel_start, sel_end)`.
pub fn paste_clipboard_into_block(
    store: ClientStore,
    note_id: Uuid,
    block_id: &str,
    sel_start: u32,
    sel_end: u32,
    plain_text: bool,
) {
    let nb = store.notebook;
    let sgen = store.session_generation.get_untracked();
    let ws_id = store.active_workspace_id.get_untracked();
    let bid = block_id.to_string();
    spawn_app(async move {
        let clip = nsh_core::prelude::clipboard_text().await;
        if store.session_generation.get_untracked() != sgen
            || store.active_workspace_id.get_untracked() != ws_id
            || !nb.is_unlocked_untracked()
        {
            return;
        }
        if clip.is_empty() {
            store.show_toast(store.tr("notebookCtxClipboardEmpty"), OpsToastTone::Info);
            return;
        }
        splice_text_into_block(store, note_id, &bid, sel_start, sel_end, &clip, plain_text);
    });
}

/// Pure synchronous helper for splicing text into a block at UTF-16 offsets
/// (used by clipboard paste & directly unit-testable).
pub fn splice_text_into_block(
    store: ClientStore,
    note_id: Uuid,
    block_id: &str,
    sel_start: u32,
    sel_end: u32,
    raw_insert: &str,
    plain_text: bool,
) -> bool {
    let nb = store.notebook;
    let bid = block_id.to_string();
    let mut mutated = false;
    let mut next_caret = sel_start;
    nb.notes.update(|all| {
        if let Some(n) = all
            .iter_mut()
            .find(|n| n.id == note_id && !n.is_trashed() && !n.is_locked_hidden())
            && let Some(blk) = n.payload.blocks.iter_mut().find(|b| b.id() == bid)
        {
            let single_line = matches!(blk, NoteBlock::Heading { .. } | NoteBlock::Todo { .. });
            let insert_str = if plain_text || single_line {
                normalize_plain_paste(raw_insert, single_line)
            } else {
                raw_insert.replace("\r\n", "\n").replace('\r', "\n")
            };
            let insert_u16 = insert_str.encode_utf16().count() as u32;
            mutated = mutate_block_editable_text(blk, |s| {
                let total_u16 = s.encode_utf16().count() as u32;
                let (eff_s, eff_e) = if sel_start == 0 && sel_end == 0 && !s.is_empty() {
                    // When unfocused block was right-clicked directly, append at end cleanly.
                    (total_u16, total_u16)
                } else {
                    (sel_start, sel_end)
                };
                let (bs, be) = utf16_range_to_byte_range(s, eff_s, eff_e);
                s.replace_range(bs..be, &insert_str);
                next_caret = eff_s.saturating_add(insert_u16);
            });
            if mutated {
                n.updated_at = Utc::now();
            }
        }
    });
    if mutated {
        nb.record_selection(block_id, next_caret, next_caret);
        nb.mobile_selection.set(None);
        nb.set_pending_focus_block(block_id.to_string());
        nb.bump_structure();
        schedule_note_save(store, note_id);
        store.show_toast(store.tr("notebookCtxPastedToast"), OpsToastTone::Success);
    }
    mutated
}

/// Wraps (or toggles) the selected UTF-16 range inside `block_id` with Markdown
/// inline syntax (`bold`, `italic`, `strike`, `code`, `link`).
pub fn apply_inline_markdown_format(
    store: ClientStore,
    note_id: Uuid,
    block_id: &str,
    sel_start: u32,
    sel_end: u32,
    style: &str,
) -> bool {
    if sel_end <= sel_start {
        return false;
    }
    let nb = store.notebook;
    let bid = block_id.to_string();
    let (prefix, suffix) = match style {
        "bold" => ("**", "**"),
        "italic" => ("*", "*"),
        "strike" => ("~~", "~~"),
        "code" => ("`", "`"),
        "link" => ("[", "](https://)"),
        _ => return false,
    };
    let mut applied = false;
    let mut new_end = sel_end;
    nb.notes.update(|all| {
        if let Some(n) = all
            .iter_mut()
            .find(|n| n.id == note_id && !n.is_trashed() && !n.is_locked_hidden())
            && let Some(blk) = n.payload.blocks.iter_mut().find(|b| b.id() == bid)
        {
            let _ = mutate_block_editable_text(blk, |s| {
                let (bs, be) = utf16_range_to_byte_range(s, sel_start, sel_end);
                if be <= bs {
                    return;
                }
                let selected = s[bs..be].to_string();
                let replacement = if style != "link"
                    && selected.starts_with(prefix)
                    && selected.ends_with(suffix)
                    && selected.len() > prefix.len() + suffix.len()
                {
                    selected[prefix.len()..selected.len() - suffix.len()].to_string()
                } else {
                    format!("{prefix}{selected}{suffix}")
                };
                let rep_u16 = replacement.encode_utf16().count() as u32;
                s.replace_range(bs..be, &replacement);
                new_end = sel_start.saturating_add(rep_u16);
                applied = true;
            });
            if applied {
                n.updated_at = Utc::now();
            }
        }
    });
    if applied {
        nb.record_selection(block_id, sel_start, new_end);
        nb.mobile_selection.set(None);
        nb.set_pending_focus_block(block_id.to_string());
        nb.bump_structure();
        schedule_note_save(store, note_id);
    }
    applied
}

/// Inserts selected notebook text as a Markdown quote into the active channel's
/// chat composer draft.
pub fn quote_text_to_channel_draft(store: ClientStore, raw_text: String) {
    let trimmed = raw_text.trim();
    if trimmed.is_empty() {
        return;
    }
    let quoted = trimmed
        .lines()
        .map(|l| format!("> {l}"))
        .collect::<Vec<_>>()
        .join("\n");
    let cur = store.composer_draft.get_untracked();
    let next = if cur.trim().is_empty() {
        format!("{quoted}\n")
    } else if cur.ends_with('\n') {
        format!("{cur}{quoted}\n")
    } else {
        format!("{cur}\n{quoted}\n")
    };
    store.composer_draft.set(next);
    store.show_toast(
        store.tr("notebookCtxQuotedToDraftToast"),
        OpsToastTone::Success,
    );
}

/// Copies the entire note as clean Markdown.
pub fn copy_note_as_markdown(store: ClientStore, note_id: Uuid) {
    let nb = store.notebook;
    flush_markdown_source_if_active(store, Some(note_id));
    let Some(note) = nb.find_any_note(note_id) else {
        return;
    };
    if note.is_locked_hidden() {
        return;
    }
    let md = note.payload.export_to_markdown();
    write_clipboard_with_toast(store, md, "toastCopiedClipboard");
}

/// Appends clipboard text as a new paragraph at the end of the document canvas.
pub fn paste_clipboard_at_canvas_end(store: ClientStore, note_id: Uuid) {
    let nb = store.notebook;
    let sgen = store.session_generation.get_untracked();
    let ws_id = store.active_workspace_id.get_untracked();
    spawn_app(async move {
        let clip = nsh_core::prelude::clipboard_text().await;
        if store.session_generation.get_untracked() != sgen
            || store.active_workspace_id.get_untracked() != ws_id
            || !nb.is_unlocked_untracked()
        {
            return;
        }
        if clip.is_empty() {
            store.show_toast(store.tr("notebookCtxClipboardEmpty"), OpsToastTone::Info);
            return;
        }
        let new_id = format!("p_{}", Uuid::new_v4().simple());
        let text = normalize_plain_paste(&clip, false);
        let mut appended = false;
        nb.notes.update(|all| {
            if let Some(n) = all
                .iter_mut()
                .find(|n| n.id == note_id && !n.is_trashed() && !n.is_locked_hidden())
            {
                n.payload.blocks.push(NoteBlock::Paragraph {
                    id: new_id.clone(),
                    text,
                });
                n.updated_at = Utc::now();
                appended = true;
            }
        });
        if appended {
            nb.set_pending_focus_block(new_id);
            nb.bump_structure();
            schedule_note_save(store, note_id);
            store.show_toast(store.tr("notebookCtxPastedToast"), OpsToastTone::Success);
        }
    });
}

pub fn read_text_field_value(
    store: ClientStore,
    note_id: Option<Uuid>,
    field: NotebookTextFieldKind,
) -> String {
    let nb = store.notebook;
    match field {
        NotebookTextFieldKind::Title => note_id
            .and_then(|id| nb.find_any_note(id))
            .filter(|n| !n.is_trashed() && !n.is_locked_hidden())
            .map_or_else(String::new, |n| n.payload.title.clone()),
        NotebookTextFieldKind::MarkdownSource => nb.md_source_draft.get_untracked(),
        NotebookTextFieldKind::Search => nb.search_query.get_untracked(),
        NotebookTextFieldKind::TagDraft => nb.tag_draft_input.get_untracked(),
        NotebookTextFieldKind::QuickTodo => nb.quick_todo_draft.get_untracked(),
    }
}

pub(super) fn write_text_field_value(
    store: ClientStore,
    note_id: Option<Uuid>,
    field: NotebookTextFieldKind,
    next: String,
) -> bool {
    let nb = store.notebook;
    match field {
        NotebookTextFieldKind::Title => {
            let Some(nid) = note_id else {
                return false;
            };
            let mut updated = false;
            nb.notes.update(|all| {
                if let Some(n) = all
                    .iter_mut()
                    .find(|n| n.id == nid && !n.is_trashed() && !n.is_locked_hidden())
                {
                    n.payload.title = next;
                    n.updated_at = Utc::now();
                    updated = true;
                }
            });
            if updated {
                nb.set_pending_focus_block(NB_FOCUS_TITLE.to_string());
                nb.bump_structure();
                schedule_note_save(store, nid);
            }
            updated
        }
        NotebookTextFieldKind::MarkdownSource => {
            let Some(nid) = note_id else {
                return false;
            };
            let eligible = nb.editor_mode.get_untracked() == NotebookEditorMode::MarkdownSource
                && nb.active_note_id.get_untracked() == Some(nid)
                && nb
                    .find_active_note(nid)
                    .is_some_and(|n| !n.is_locked_hidden());
            if !eligible {
                return false;
            }
            update_markdown_source_text(store, nid, next);
            true
        }
        NotebookTextFieldKind::Search => {
            flush_markdown_source_if_active(store, None);
            nb.set_search_query(next);
            nb.sync_active_note_to_filtered();
            true
        }
        NotebookTextFieldKind::TagDraft => {
            nb.tag_draft_input.set(next);
            true
        }
        NotebookTextFieldKind::QuickTodo => {
            nb.quick_todo_draft.set(next);
            true
        }
    }
}

pub fn copy_text_field(
    store: ClientStore,
    note_id: Option<Uuid>,
    field: NotebookTextFieldKind,
    sel_start: u32,
    sel_end: u32,
) {
    let full = read_text_field_value(store, note_id, field);
    let text = if sel_end > sel_start {
        let (bs, be) = utf16_range_to_byte_range(&full, sel_start, sel_end);
        full[bs..be].to_string()
    } else {
        full
    };
    if !text.is_empty() {
        write_clipboard_with_toast(store, text, "toastCopiedClipboard");
    }
}

pub fn cut_text_field(
    store: ClientStore,
    note_id: Option<Uuid>,
    field: NotebookTextFieldKind,
    sel_start: u32,
    sel_end: u32,
) {
    let mut full = read_text_field_value(store, note_id, field);
    if full.is_empty() {
        return;
    }
    let cut_str = if sel_end > sel_start {
        let (bs, be) = utf16_range_to_byte_range(&full, sel_start, sel_end);
        let slice = full[bs..be].to_string();
        full.replace_range(bs..be, "");
        slice
    } else {
        std::mem::take(&mut full)
    };
    if !cut_str.is_empty() && write_text_field_value(store, note_id, field, full) {
        write_clipboard_with_toast(store, cut_str, "notebookCtxCutToast");
    }
}

pub fn paste_text_field(
    store: ClientStore,
    note_id: Option<Uuid>,
    field: NotebookTextFieldKind,
    sel_start: u32,
    sel_end: u32,
    plain_text: bool,
) {
    let nb = store.notebook;
    let sgen = store.session_generation.get_untracked();
    let ws_id = store.active_workspace_id.get_untracked();
    spawn_app(async move {
        let clip = nsh_core::prelude::clipboard_text().await;
        if store.session_generation.get_untracked() != sgen
            || store.active_workspace_id.get_untracked() != ws_id
            || !nb.is_unlocked_untracked()
        {
            return;
        }
        if field == NotebookTextFieldKind::MarkdownSource
            && (nb.editor_mode.get_untracked() != NotebookEditorMode::MarkdownSource
                || nb.active_note_id.get_untracked() != note_id)
        {
            return;
        }
        if clip.is_empty() {
            store.show_toast(store.tr("notebookCtxClipboardEmpty"), OpsToastTone::Info);
            return;
        }
        let mut full = read_text_field_value(store, note_id, field);
        let single_line = field != NotebookTextFieldKind::MarkdownSource;
        let insert_str = if plain_text || single_line {
            normalize_plain_paste(&clip, single_line)
        } else {
            clip.replace("\r\n", "\n").replace('\r', "\n")
        };
        let total_u16 = full.encode_utf16().count() as u32;
        let (eff_s, eff_e) = if sel_start == 0 && sel_end == 0 && !full.is_empty() {
            (total_u16, total_u16)
        } else {
            (sel_start, sel_end)
        };
        let (bs, be) = utf16_range_to_byte_range(&full, eff_s, eff_e);
        full.replace_range(bs..be, &insert_str);
        if write_text_field_value(store, note_id, field, full) {
            store.show_toast(store.tr("notebookCtxPastedToast"), OpsToastTone::Success);
        }
    });
}

pub fn clear_text_field(store: ClientStore, note_id: Option<Uuid>, field: NotebookTextFieldKind) {
    let _ = write_text_field_value(store, note_id, field, String::new());
}
