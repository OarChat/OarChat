use crate::traits::{CoreError, CoreResult, LocalDraftRecord, LocalStore, OutboxEntry};
use chrono::Utc;
use rusqlite::{Connection, OpenFlags, types::ValueRef};
use std::path::{Path, PathBuf};
use uuid::Uuid;

pub use crate::LEGACY_MIGRATION_PREF_KEY as MIGRATION_PREF_KEY;

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct LegacyMigrationSummary {
    pub already_migrated: bool,
    pub found_legacy_db: bool,
    pub imported_outbox: usize,
    pub imported_drafts: usize,
}

macro_rules! lm_fns {
    ($($vis:vis fn $n:ident $(<$lt:lifetime>)? ($($a:tt)*) -> $r:ty => $b:expr;)*) => { $($vis fn $n $(<$lt>)? ($($a)*) -> $r { $b })* };
}

lm_fns! {
    fn se(e: rusqlite::Error) -> CoreError => CoreError::Storage(e.to_string());
    fn mk_ob(cid: Uuid, uid: Option<Uuid>, ch: Uuid, pid: Option<Uuid>, text: String) -> OutboxEntry => OutboxEntry {
        client_msg_id: cid, user_id: uid, channel_id: ch, parent_id: pid, text, attachments: Vec::new(), mention_user_ids: Vec::new(), reply_to_message_id: None, created_at: Utc::now(), attempts: 0,
    };
    fn user_pref_key(uid: Uuid) -> String => format!("{MIGRATION_PREF_KEY}.{uid}");
    fn is_done_for_user(t: &dyn LocalStore, uid: Option<Uuid>) -> CoreResult<bool> => {
        if t.get_preference(MIGRATION_PREF_KEY)?.as_deref() == Some("1") {
            return Ok(true);
        }
        if let Some(u) = uid
            && t.get_preference(&user_pref_key(u))?.as_deref() == Some("1")
        {
            return Ok(true);
        }
        Ok(false)
    };
    pub fn migrate_legacy_drift_from_candidates(c: &[PathBuf], t: &dyn LocalStore) -> CoreResult<LegacyMigrationSummary> => migrate_legacy_drift_from_candidates_with_user(c, t, None);
    pub fn migrate_legacy_drift_db(p: &Path, t: &dyn LocalStore) -> CoreResult<LegacyMigrationSummary> => migrate_legacy_drift_db_with_user(p, t, None);
    pub fn migrate_legacy_drift_from_candidates_with_user(cands: &[PathBuf], target: &dyn LocalStore, uid: Option<Uuid>) -> CoreResult<LegacyMigrationSummary> => {
        if is_done_for_user(target, uid)? { return Ok(LegacyMigrationSummary { already_migrated: true, ..Default::default() }); }
        for p in cands.iter().filter(|p| p.is_file()) {
            if let Ok(s) = migrate_legacy_drift_db_with_user(p, target, uid) && (s.found_legacy_db || s.already_migrated) { return Ok(s); }
        }
        Ok(LegacyMigrationSummary::default())
    };
    // Migrates legacy Flutter Drift outbox/drafts strictly scoped to `uid` (used when
    // deferred migration runs on first post-upgrade login, e.g. Android):
    // - Rows carrying an explicit `user_id`/`sender_id` are imported ONLY when equal to `uid`.
    // - Untagged rows (older Drift schema without a `user_id` column) are imported ONLY if
    //   the legacy DB contains no rows explicitly owned by a different user.
    pub fn migrate_legacy_drift_from_candidates_matching_user(cands: &[PathBuf], target: &dyn LocalStore, uid: Uuid) -> CoreResult<LegacyMigrationSummary> => {
        if is_done_for_user(target, Some(uid))? { return Ok(LegacyMigrationSummary { already_migrated: true, ..Default::default() }); }
        for p in cands.iter().filter(|p| p.is_file()) {
            if let Ok(s) = migrate_legacy_drift_db_matching_user(p, target, uid) && (s.found_legacy_db || s.already_migrated) { return Ok(s); }
        }
        Ok(LegacyMigrationSummary::default())
    };
    fn rstr(r: &rusqlite::Row<'_>, i: usize) -> rusqlite::Result<Option<String>> => Ok(match r.get_ref(i)? {
        ValueRef::Text(b) => String::from_utf8(b.to_vec()).ok(),
        ValueRef::Integer(n) => Some(n.to_string()),
        ValueRef::Real(f) => Some(f.to_string()),
        ValueRef::Null | ValueRef::Blob(_) => None,
    });
    fn ruuid(r: &rusqlite::Row<'_>, i: usize) -> rusqlite::Result<Option<Uuid>> => Ok(rstr(r, i)?.and_then(|s| Uuid::parse_str(s.trim()).ok()));
    fn pick<'a>(cols: &[String], cands: &[&'a str]) -> Option<&'a str> => cands.iter().copied().find(|c| cols.iter().any(|e| e.eq_ignore_ascii_case(c)));
}

fn table_cols(c: &Connection, t: &str) -> CoreResult<Vec<String>> {
    if c.query_row(
        "SELECT count(*) FROM sqlite_master WHERE type='table' AND name=?1",
        [t],
        |r| r.get::<_, i64>(0),
    )
    .map_err(se)?
        == 0
    {
        return Ok(Vec::new());
    }
    c.prepare(&format!("PRAGMA table_info({t})"))
        .map_err(se)?
        .query_map([], |r| r.get(1))
        .map_err(se)?
        .collect::<Result<_, _>>()
        .map_err(se)
}

pub fn migrate_legacy_drift_db_with_user(
    path: &Path,
    target: &dyn LocalStore,
    fb_uid: Option<Uuid>,
) -> CoreResult<LegacyMigrationSummary> {
    migrate_legacy_drift_db_impl(path, target, fb_uid, false)
}

pub fn migrate_legacy_drift_db_matching_user(
    path: &Path,
    target: &dyn LocalStore,
    uid: Uuid,
) -> CoreResult<LegacyMigrationSummary> {
    migrate_legacy_drift_db_impl(path, target, Some(uid), true)
}

fn migrate_legacy_drift_db_impl(
    path: &Path,
    target: &dyn LocalStore,
    fb_uid: Option<Uuid>,
    strict_owner_filter: bool,
) -> CoreResult<LegacyMigrationSummary> {
    if is_done_for_user(target, fb_uid)? {
        return Ok(LegacyMigrationSummary {
            already_migrated: true,
            ..Default::default()
        });
    }
    if !path.is_file() {
        return Ok(LegacyMigrationSummary::default());
    }
    let conn = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY).map_err(se)?;
    let (mut found, mut outbox, mut drafts) = (false, Vec::new(), Vec::new());
    let mut foreign_owner_seen = false;

    for t in ["outbox_messages", "local_outbox", "pending_messages"] {
        let cols = table_cols(&conn, t)?;
        let (Some(ic), Some(cc), Some(tc)) = (
            pick(&cols, &["client_msg_id", "client_id", "id"]),
            pick(&cols, &["channel_id"]),
            pick(&cols, &["text", "body_text", "body", "content"]),
        ) else {
            continue;
        };
        found = true;
        let (pc, uc) = (
            pick(&cols, &["parent_id", "root_message_id"]).unwrap_or("NULL"),
            pick(&cols, &["user_id", "sender_id"]).unwrap_or("NULL"),
        );
        let mut s = conn
            .prepare(&format!("SELECT {ic},{cc},{pc},{tc},{uc} FROM {t}"))
            .map_err(se)?;
        for (cid, ch, pid, txt, uid) in s
            .query_map([], |r| {
                Ok((
                    ruuid(r, 0)?,
                    ruuid(r, 1)?,
                    ruuid(r, 2)?,
                    rstr(r, 3)?,
                    ruuid(r, 4)?,
                ))
            })
            .map_err(se)?
            .flatten()
        {
            if let (Some(cid), Some(ch), Some(txt)) = (cid, ch, txt) {
                if strict_owner_filter
                    && let (Some(row_uid), Some(expected)) = (uid, fb_uid)
                    && row_uid != expected
                {
                    foreign_owner_seen = true;
                    continue;
                }
                // Keep raw `uid` (`Option<Uuid>`) during scanning so `strict_owner_filter`
                // can accurately drop untagged rows when foreign-owned rows exist (S4-5).
                outbox.push(mk_ob(cid, uid, ch, pid, txt));
            }
        }
        break;
    }

    for t in ["local_drafts", "channel_drafts", "drafts"] {
        let cols = table_cols(&conn, t)?;
        let (Some(cc), Some(tc)) = (
            pick(&cols, &["channel_id"]),
            pick(&cols, &["text", "draft_text", "body", "content"]),
        ) else {
            continue;
        };
        found = true;
        let uc = pick(&cols, &["user_id", "owner_user_id"]).unwrap_or("NULL");
        let mut s = conn
            .prepare(&format!("SELECT {cc},{tc},{uc} FROM {t}"))
            .map_err(se)?;
        for (cid, txt, row_uid) in s
            .query_map([], |r| Ok((ruuid(r, 0)?, rstr(r, 1)?, ruuid(r, 2)?)))
            .map_err(se)?
            .flatten()
        {
            if let (Some(channel_id), Some(text)) = (cid, txt)
                && !text.trim().is_empty()
            {
                if strict_owner_filter
                    && let (Some(ru), Some(expected)) = (row_uid, fb_uid)
                    && ru != expected
                {
                    foreign_owner_seen = true;
                    continue;
                }
                // Keep raw `row_uid` (`Option<Uuid>`) until post-scan owner filtering (S4-5).
                drafts.push(LocalDraftRecord {
                    channel_id,
                    owner_user_id: row_uid,
                    text,
                    mentions: Vec::new(),
                    updated_at: Utc::now(),
                });
            }
        }
        break;
    }

    if !found {
        return Ok(LegacyMigrationSummary::default());
    }
    if strict_owner_filter && foreign_owner_seen {
        // Legacy DB contains explicit rows owned by a different account; refuse to
        // adopt untagged (`None`) rows alongside foreign-owned rows (S4-5).
        outbox.retain(|e| e.user_id.is_some() && e.user_id == fb_uid);
        drafts.retain(|d| d.owner_user_id.is_some() && d.owner_user_id == fb_uid);
    } else if let Some(expected) = fb_uid {
        for e in &mut outbox {
            if e.user_id.is_none() {
                e.user_id = Some(expected);
            }
        }
        for d in &mut drafts {
            if d.owner_user_id.is_none() {
                d.owner_user_id = Some(expected);
            }
        }
    }
    if !outbox.is_empty() {
        target.enqueue_outbox_batch(&outbox)?;
    }
    let imported_drafts = if drafts.is_empty() {
        0
    } else {
        target.seed_drafts_if_absent(&drafts)?.len()
    };
    if strict_owner_filter && foreign_owner_seen {
        // Only stamp the per-user completion marker when foreign-owned rows were
        // skipped so another user on a shared device can still migrate their own
        // tagged rows later (S4-5).
        if let Some(u) = fb_uid {
            target.set_preference(&user_pref_key(u), "1")?;
        }
    } else {
        target.set_preference(MIGRATION_PREF_KEY, "1")?;
        if let Some(u) = fb_uid {
            target.set_preference(&user_pref_key(u), "1")?;
        }
    }
    Ok(LegacyMigrationSummary {
        already_migrated: false,
        found_legacy_db: true,
        imported_outbox: outbox.len(),
        imported_drafts,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::SqliteLocalStore;

    #[test]
    fn missing_legacy_db_does_not_mark_migrated() {
        let target = SqliteLocalStore::open_in_memory().unwrap();
        let missing = std::env::temp_dir().join("oarchat_definitely_missing_drift.sqlite");
        let summary = migrate_legacy_drift_from_candidates(&[missing], &target).unwrap();
        assert!(!summary.found_legacy_db);
        assert!(!summary.already_migrated);
        assert_eq!(target.get_preference(MIGRATION_PREF_KEY).unwrap(), None);
    }

    #[test]
    fn imports_unsent_drift_outbox_and_drafts_idempotently() {
        let legacy_path = std::env::temp_dir().join(format!(
            "oarchat_legacy_drift_fixture_{}.sqlite",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&legacy_path);

        let ch_id = Uuid::new_v4();
        let msg_id = Uuid::new_v4();
        {
            let conn = Connection::open(&legacy_path).unwrap();
            conn.execute_batch(
                "CREATE TABLE local_outbox (
                    client_id TEXT PRIMARY KEY,
                    channel_id TEXT NOT NULL,
                    root_message_id TEXT,
                    body_text TEXT NOT NULL
                 );
                 CREATE TABLE channel_drafts (
                    channel_id TEXT PRIMARY KEY,
                    draft_text TEXT NOT NULL
                 );",
            )
            .unwrap();
            conn.execute(
                "INSERT INTO local_outbox VALUES(?1, ?2, NULL, 'offline draft msg')",
                [msg_id.to_string(), ch_id.to_string()],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO channel_drafts VALUES(?1, 'unsent channel draft')",
                [ch_id.to_string()],
            )
            .unwrap();
        }

        let target = SqliteLocalStore::open_in_memory().unwrap();
        let first =
            migrate_legacy_drift_from_candidates(std::slice::from_ref(&legacy_path), &target)
                .unwrap();
        assert!(first.found_legacy_db);
        assert!(!first.already_migrated);
        assert_eq!(first.imported_outbox, 1);
        assert_eq!(first.imported_drafts, 1);

        let second =
            migrate_legacy_drift_from_candidates(std::slice::from_ref(&legacy_path), &target)
                .unwrap();
        assert!(second.already_migrated);
        assert_eq!(target.list_outbox().unwrap().len(), 1);
        assert_eq!(
            target.load_draft(ch_id).unwrap().unwrap().text,
            "unsent channel draft"
        );

        let _ = std::fs::remove_file(&legacy_path);
    }

    #[test]
    fn matching_user_migration_imports_own_rows_and_skips_foreign_user_rows() {
        let legacy_path = std::env::temp_dir().join(format!(
            "oarchat_legacy_drift_owner_filter_{}.sqlite",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&legacy_path);

        let user_a = Uuid::new_v4();
        let user_b = Uuid::new_v4();
        let ch_a = Uuid::new_v4();
        let ch_b = Uuid::new_v4();
        let msg_a = Uuid::new_v4();
        let msg_b = Uuid::new_v4();
        {
            let conn = Connection::open(&legacy_path).unwrap();
            conn.execute_batch(
                "CREATE TABLE local_outbox (
                    client_id TEXT PRIMARY KEY,
                    channel_id TEXT NOT NULL,
                    root_message_id TEXT,
                    body_text TEXT NOT NULL,
                    user_id TEXT
                 );
                 CREATE TABLE channel_drafts (
                    channel_id TEXT PRIMARY KEY,
                    draft_text TEXT NOT NULL,
                    user_id TEXT
                 );",
            )
            .unwrap();
            conn.execute(
                "INSERT INTO local_outbox VALUES(?1, ?2, NULL, 'msg from A', ?3)",
                [msg_a.to_string(), ch_a.to_string(), user_a.to_string()],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO local_outbox VALUES(?1, ?2, NULL, 'msg from B', ?3)",
                [msg_b.to_string(), ch_b.to_string(), user_b.to_string()],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO channel_drafts VALUES(?1, 'draft A', ?2)",
                [ch_a.to_string(), user_a.to_string()],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO channel_drafts VALUES(?1, 'draft B', ?2)",
                [ch_b.to_string(), user_b.to_string()],
            )
            .unwrap();
        }

        let target = SqliteLocalStore::open_in_memory().unwrap();
        let res = migrate_legacy_drift_from_candidates_matching_user(
            std::slice::from_ref(&legacy_path),
            &target,
            user_a,
        )
        .unwrap();
        assert!(res.found_legacy_db);
        assert_eq!(res.imported_outbox, 1);
        assert_eq!(res.imported_drafts, 1);
        assert_eq!(target.list_outbox().unwrap()[0].client_msg_id, msg_a);
        assert_eq!(target.load_draft(ch_a).unwrap().unwrap().text, "draft A");
        assert!(target.load_draft(ch_b).unwrap().is_none());

        let _ = std::fs::remove_file(&legacy_path);
    }

    #[test]
    fn s4_5_strict_owner_filter_drops_untagged_rows_when_foreign_owner_exists_and_scopes_marker() {
        let legacy_path = std::env::temp_dir().join(format!(
            "oarchat_legacy_drift_s45_shared_device_{}.sqlite",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&legacy_path);

        let user_a = Uuid::new_v4();
        let user_b = Uuid::new_v4();
        let ch_a = Uuid::new_v4();
        let ch_untagged = Uuid::new_v4();
        let ch_b = Uuid::new_v4();
        let msg_a = Uuid::new_v4();
        let msg_untagged = Uuid::new_v4();
        let msg_b = Uuid::new_v4();
        {
            let conn = Connection::open(&legacy_path).unwrap();
            conn.execute_batch(
                "CREATE TABLE local_outbox (
                    client_id TEXT PRIMARY KEY,
                    channel_id TEXT NOT NULL,
                    root_message_id TEXT,
                    body_text TEXT NOT NULL,
                    user_id TEXT
                 );
                 CREATE TABLE channel_drafts (
                    channel_id TEXT PRIMARY KEY,
                    draft_text TEXT NOT NULL,
                    user_id TEXT
                 );",
            )
            .unwrap();
            conn.execute(
                "INSERT INTO local_outbox VALUES(?1, ?2, NULL, 'msg from A', ?3)",
                [msg_a.to_string(), ch_a.to_string(), user_a.to_string()],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO local_outbox VALUES(?1, ?2, NULL, 'untagged secret msg', NULL)",
                [msg_untagged.to_string(), ch_untagged.to_string()],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO local_outbox VALUES(?1, ?2, NULL, 'msg from B', ?3)",
                [msg_b.to_string(), ch_b.to_string(), user_b.to_string()],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO channel_drafts VALUES(?1, 'draft A', ?2)",
                [ch_a.to_string(), user_a.to_string()],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO channel_drafts VALUES(?1, 'untagged secret draft', NULL)",
                [ch_untagged.to_string()],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO channel_drafts VALUES(?1, 'draft B', ?2)",
                [ch_b.to_string(), user_b.to_string()],
            )
            .unwrap();
        }

        let target = SqliteLocalStore::open_in_memory().unwrap();
        // User B logs in first on shared device:
        // - MUST NOT adopt untagged rows when User A's foreign rows exist!
        // - MUST ONLY import User B's explicitly tagged rows!
        // - MUST NOT stamp global MIGRATION_PREF_KEY so User A can still migrate later!
        let res_b = migrate_legacy_drift_from_candidates_matching_user(
            std::slice::from_ref(&legacy_path),
            &target,
            user_b,
        )
        .unwrap();
        assert!(res_b.found_legacy_db);
        assert!(!res_b.already_migrated);
        assert_eq!(res_b.imported_outbox, 1);
        assert_eq!(res_b.imported_drafts, 1);
        let ob_b = target.list_outbox().unwrap();
        assert_eq!(ob_b.len(), 1);
        assert_eq!(ob_b[0].client_msg_id, msg_b);
        assert_eq!(ob_b[0].user_id, Some(user_b));
        assert_eq!(target.load_draft(ch_b).unwrap().unwrap().text, "draft B");
        assert!(target.load_draft(ch_untagged).unwrap().is_none());
        assert!(target.load_draft(ch_a).unwrap().is_none());
        assert_eq!(target.get_preference(MIGRATION_PREF_KEY).unwrap(), None);

        // User B re-running migration is idempotent via per-user marker.
        let res_b2 = migrate_legacy_drift_from_candidates_matching_user(
            std::slice::from_ref(&legacy_path),
            &target,
            user_b,
        )
        .unwrap();
        assert!(res_b2.already_migrated);

        // Account switch clears B's data via reset_for_owner while preserving B's per-user marker;
        // User A logging in later MUST still migrate User A's explicitly tagged rows!
        target
            .reset_for_owner("owner_key", &user_a.to_string(), "adopted_key")
            .unwrap();
        let res_a = migrate_legacy_drift_from_candidates_matching_user(
            std::slice::from_ref(&legacy_path),
            &target,
            user_a,
        )
        .unwrap();
        assert!(res_a.found_legacy_db);
        assert!(!res_a.already_migrated);
        assert_eq!(res_a.imported_outbox, 1);
        assert_eq!(res_a.imported_drafts, 1);
        assert_eq!(target.list_outbox().unwrap()[0].client_msg_id, msg_a);
        assert_eq!(target.load_draft(ch_a).unwrap().unwrap().text, "draft A");
        assert!(target.load_draft(ch_untagged).unwrap().is_none());

        let _ = std::fs::remove_file(&legacy_path);
    }
}
