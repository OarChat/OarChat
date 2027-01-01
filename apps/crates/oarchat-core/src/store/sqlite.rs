use crate::traits::{CoreError, CoreResult, LocalDraftRecord, LocalStore, OutboxEntry};
use oarchat_protocol::{
    ChannelDto, IssueDto, MessageDto, NotebookFolderDto, NotebookNoteDto, NotebookVaultDto,
};
use rusqlite::{
    CachedStatement, Connection, OptionalExtension, Params, Transaction, TransactionBehavior,
    params,
};
use serde::{Serialize, de::DeserializeOwned};
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, MutexGuard};
use uuid::Uuid;

const FTS_PRUNE_COMPACT_THRESHOLD: usize = 128;

fn se(e: rusqlite::Error) -> CoreError {
    CoreError::Storage(e.to_string())
}
fn pe(e: serde_json::Error) -> CoreError {
    CoreError::Protocol(e.to_string())
}
fn to_json<T: Serialize>(v: &T) -> CoreResult<String> {
    serde_json::to_string(v).map_err(pe)
}
fn prep<'a>(c: &'a Connection, sql: &str) -> CoreResult<CachedStatement<'a>> {
    c.prepare_cached(sql).map_err(se)
}

#[inline]
fn usize_to_i64(n: usize) -> i64 {
    i64::try_from(n).unwrap_or(i64::MAX)
}

fn has_col(c: &Connection, tbl: &str, col: &str) -> CoreResult<bool> {
    let mut s = c
        .prepare(&format!("PRAGMA table_info({tbl})"))
        .map_err(se)?;
    let rows = s.query_map([], |r| r.get::<_, String>(1)).map_err(se)?;
    let cols: Vec<String> = rows.collect::<Result<_, _>>().map_err(se)?;
    Ok(cols.iter().any(|n| n == col))
}

macro_rules! sql_consts { ($($k:ident : $v:literal);* $(;)?) => { $(const $k: &str = $v;)* }; }
sql_consts!(
    S_PRAGMAS: "PRAGMA journal_mode=WAL; PRAGMA synchronous=NORMAL; PRAGMA busy_timeout=5000; PRAGMA temp_store=MEMORY; PRAGMA mmap_size=134217728; PRAGMA foreign_keys=ON; PRAGMA secure_delete=ON;";
    S_SCHEMA: "CREATE TABLE IF NOT EXISTS channels(id TEXT PRIMARY KEY,workspace_id TEXT NOT NULL,name TEXT NOT NULL,sort_index INTEGER NOT NULL DEFAULT 0,payload_json TEXT NOT NULL); DROP INDEX IF EXISTS idx_channels_workspace; CREATE INDEX IF NOT EXISTS idx_channels_workspace_name ON channels(workspace_id,name); CREATE TABLE IF NOT EXISTS messages(id TEXT PRIMARY KEY,channel_id TEXT NOT NULL,parent_id TEXT,seq INTEGER NOT NULL,body_text TEXT NOT NULL,payload_json TEXT NOT NULL); DROP INDEX IF EXISTS idx_messages_ch_seq; CREATE INDEX IF NOT EXISTS idx_messages_ch_root_seq ON messages(channel_id,seq DESC) WHERE parent_id IS NULL; CREATE INDEX IF NOT EXISTS idx_messages_parent_id ON messages(parent_id) WHERE parent_id IS NOT NULL; CREATE INDEX IF NOT EXISTS idx_messages_channel_id ON messages(channel_id); CREATE VIRTUAL TABLE IF NOT EXISTS messages_fts USING fts5(body_text); CREATE TABLE IF NOT EXISTS deleted_message_tombstones(message_id TEXT PRIMARY KEY,deleted_at INTEGER NOT NULL DEFAULT 0); CREATE TABLE IF NOT EXISTS outbox(client_msg_id TEXT PRIMARY KEY,channel_id TEXT NOT NULL DEFAULT '',created_at TEXT NOT NULL,payload_json TEXT NOT NULL); CREATE INDEX IF NOT EXISTS idx_outbox_created ON outbox(created_at); CREATE TABLE IF NOT EXISTS drafts(channel_id TEXT PRIMARY KEY,payload_json TEXT NOT NULL); CREATE TABLE IF NOT EXISTS preferences(key TEXT PRIMARY KEY,value TEXT NOT NULL);";
    S_IDX_MSG_EXTRA: "CREATE INDEX IF NOT EXISTS idx_messages_parent_id ON messages(parent_id) WHERE parent_id IS NOT NULL; CREATE INDEX IF NOT EXISTS idx_messages_channel_id ON messages(channel_id);";
    S_UPG_TOMBSTONES: "CREATE TABLE IF NOT EXISTS deleted_message_tombstones(message_id TEXT PRIMARY KEY,deleted_at INTEGER NOT NULL DEFAULT 0);";
    S_UPG_CH_SORT: "ALTER TABLE channels ADD COLUMN sort_index INTEGER NOT NULL DEFAULT 0;";
    S_IDX_CH_SORT: "CREATE INDEX IF NOT EXISTS idx_channels_workspace_sort ON channels(workspace_id,sort_index,name)";
    S_UPG_OB: "ALTER TABLE outbox ADD COLUMN channel_id TEXT NOT NULL DEFAULT ''; UPDATE outbox SET channel_id=COALESCE(json_extract(payload_json,'$.channel_id'),'') WHERE channel_id='';";
    S_IDX_OB: "CREATE INDEX IF NOT EXISTS idx_outbox_channel_created ON outbox(channel_id,created_at)";
    S_UPG_FTS: "DROP TABLE messages_fts; CREATE VIRTUAL TABLE messages_fts USING fts5(body_text); INSERT INTO messages_fts(rowid,body_text) SELECT rowid,body_text FROM messages WHERE body_text!='';";
    S_UP_CH: "INSERT INTO channels(id,workspace_id,name,sort_index,payload_json) VALUES(?1,?2,?3,?4,?5) ON CONFLICT(id) DO UPDATE SET workspace_id=excluded.workspace_id,name=excluded.name,sort_index=excluded.sort_index,payload_json=excluded.payload_json";
    S_UP_CH_KEEP: "INSERT INTO channels(id,workspace_id,name,sort_index,payload_json) VALUES(?1,?2,?3,COALESCE((SELECT MAX(sort_index)+1 FROM channels WHERE workspace_id=?2),0),?4) ON CONFLICT(id) DO UPDATE SET workspace_id=excluded.workspace_id,name=excluded.name,payload_json=excluded.payload_json";
    S_LS_CH: "SELECT payload_json FROM channels WHERE workspace_id=?1 ORDER BY sort_index ASC,name ASC";
    S_EX_MSG: "SELECT rowid,body_text,payload_json FROM messages WHERE id=?1";
    S_UP_MSG: "INSERT INTO messages(id,channel_id,parent_id,seq,body_text,payload_json) VALUES(?1,?2,?3,?4,?5,?6) ON CONFLICT(id) DO UPDATE SET seq=excluded.seq,body_text=excluded.body_text,payload_json=excluded.payload_json RETURNING rowid";
    S_DEL_FTS: "DELETE FROM messages_fts WHERE rowid=?1";
    S_OPTIMIZE_FTS: "INSERT INTO messages_fts(messages_fts) VALUES('optimize')";
    S_INS_FTS: "INSERT INTO messages_fts(rowid,body_text) VALUES(?1,?2)";
    S_DEL_MSG: "DELETE FROM messages WHERE rowid=?1";
    S_LS_MSG: "SELECT payload_json FROM (SELECT seq,payload_json FROM messages WHERE channel_id=?1 AND parent_id IS NULL ORDER BY seq DESC LIMIT ?2) ORDER BY seq ASC";
    S_LS_REPLIES: "SELECT payload_json FROM (SELECT seq,payload_json FROM messages WHERE parent_id=?1 ORDER BY seq DESC LIMIT ?2) ORDER BY seq ASC";
    S_SRCH: "SELECT m.payload_json FROM messages_fts JOIN messages m ON m.rowid=messages_fts.rowid LEFT JOIN channels c ON c.id=m.channel_id WHERE (?1 IS NULL OR c.workspace_id=?1) AND messages_fts MATCH ?2 ORDER BY COALESCE(unixepoch(json_extract(m.payload_json,'$.created_at'),'subsec'),0) DESC, m.seq DESC LIMIT ?3";
    S_PRUNE: "SELECT rowid, id FROM messages WHERE channel_id=?1 AND parent_id IS NULL ORDER BY seq DESC LIMIT -1 OFFSET ?2";
    S_PRUNE_REPLIES: "SELECT rowid FROM messages WHERE channel_id=?1 AND parent_id=?2";
    S_PRUNE_ORPHAN_REPLIES: "SELECT rowid FROM messages WHERE channel_id=?1 AND parent_id IS NOT NULL AND parent_id NOT IN (SELECT id FROM messages WHERE channel_id=?1 AND parent_id IS NULL)";
    S_UP_OB: "INSERT INTO outbox(client_msg_id,channel_id,created_at,payload_json) VALUES(?1,?2,?3,?4) ON CONFLICT(client_msg_id) DO UPDATE SET channel_id=excluded.channel_id,payload_json=excluded.payload_json";
    S_LS_OB: "SELECT payload_json FROM outbox ORDER BY created_at ASC";
    S_LS_OB_CH: "SELECT payload_json FROM outbox WHERE channel_id=?1 ORDER BY created_at ASC";
    S_ADOPT_OB: "UPDATE outbox SET channel_id=?2,payload_json=?3 WHERE client_msg_id=?1";
    S_UP_DR: "INSERT INTO drafts(channel_id,payload_json) VALUES(?1,?2) ON CONFLICT(channel_id) DO UPDATE SET payload_json=excluded.payload_json";
    S_SEED_DR: "INSERT OR IGNORE INTO drafts(channel_id,payload_json) VALUES(?1,?2)";
    S_UP_PREF: "INSERT INTO preferences(key,value) VALUES(?1,?2) ON CONFLICT(key) DO UPDATE SET value=excluded.value";
    S_UPG_NOTEBOOK: "CREATE TABLE IF NOT EXISTS notebook_vault_cache(user_id TEXT PRIMARY KEY,payload_json TEXT NOT NULL); CREATE TABLE IF NOT EXISTS notebook_notes_cache(id TEXT PRIMARY KEY,workspace_id TEXT NOT NULL,updated_at TEXT NOT NULL,payload_json TEXT NOT NULL); CREATE INDEX IF NOT EXISTS idx_notebook_notes_ws_updated ON notebook_notes_cache(workspace_id,updated_at DESC); CREATE TABLE IF NOT EXISTS notebook_folders_cache(id TEXT PRIMARY KEY,workspace_id TEXT NOT NULL,sort_order INTEGER NOT NULL DEFAULT 0,payload_json TEXT NOT NULL); CREATE INDEX IF NOT EXISTS idx_notebook_folders_ws ON notebook_folders_cache(workspace_id,sort_order ASC);";
    S_UPG_ISSUES: "CREATE TABLE IF NOT EXISTS issues_cache(id TEXT PRIMARY KEY,workspace_id TEXT NOT NULL,issue_key TEXT NOT NULL,updated_at TEXT NOT NULL,search_text TEXT NOT NULL,payload_json TEXT NOT NULL); CREATE INDEX IF NOT EXISTS idx_issues_cache_ws_updated ON issues_cache(workspace_id,updated_at DESC); CREATE VIRTUAL TABLE IF NOT EXISTS issues_fts USING fts5(search_text);";
    S_UP_ISSUE: "INSERT INTO issues_cache(id,workspace_id,issue_key,updated_at,search_text,payload_json) VALUES(?1,?2,?3,?4,?5,?6) ON CONFLICT(id) DO UPDATE SET workspace_id=excluded.workspace_id,issue_key=excluded.issue_key,updated_at=excluded.updated_at,search_text=excluded.search_text,payload_json=excluded.payload_json RETURNING rowid";
    S_LS_ISSUES: "SELECT payload_json FROM issues_cache WHERE workspace_id=?1 ORDER BY updated_at DESC";
    S_SRCH_ISSUES: "SELECT i.payload_json FROM issues_fts JOIN issues_cache i ON i.rowid=issues_fts.rowid WHERE i.workspace_id=?1 AND issues_fts MATCH ?2 ORDER BY i.updated_at DESC LIMIT ?3";
    S_CLEAR_ISSUES: "DELETE FROM issues_cache; DELETE FROM issues_fts; INSERT INTO issues_fts(issues_fts) VALUES('rebuild');";
    S_UP_NB_VAULT: "INSERT INTO notebook_vault_cache(user_id,payload_json) VALUES(?1,?2) ON CONFLICT(user_id) DO UPDATE SET payload_json=excluded.payload_json";
    S_UP_NB_NOTE: "INSERT INTO notebook_notes_cache(id,workspace_id,updated_at,payload_json) VALUES(?1,?2,?3,?4) ON CONFLICT(id) DO UPDATE SET workspace_id=excluded.workspace_id,updated_at=excluded.updated_at,payload_json=excluded.payload_json";
    S_LS_NB_NOTES: "SELECT payload_json FROM notebook_notes_cache WHERE workspace_id=?1 ORDER BY updated_at DESC";
    S_UP_NB_FOLDER: "INSERT INTO notebook_folders_cache(id,workspace_id,sort_order,payload_json) VALUES(?1,?2,?3,?4) ON CONFLICT(id) DO UPDATE SET workspace_id=excluded.workspace_id,sort_order=excluded.sort_order,payload_json=excluded.payload_json";
    S_LS_NB_FOLDERS: "SELECT payload_json FROM notebook_folders_cache WHERE workspace_id=?1 ORDER BY sort_order ASC";
    S_CLEAR_NB: "DELETE FROM notebook_vault_cache; DELETE FROM notebook_notes_cache; DELETE FROM notebook_folders_cache;";
    S_CLEAR_MSG_CACHE: "DELETE FROM messages; DELETE FROM messages_fts; INSERT INTO messages_fts(messages_fts) VALUES('rebuild');";
    S_CLEAR: "DELETE FROM channels; DELETE FROM messages; DELETE FROM messages_fts; INSERT INTO messages_fts(messages_fts) VALUES('rebuild'); DELETE FROM deleted_message_tombstones; DELETE FROM outbox; DELETE FROM drafts; DELETE FROM notebook_vault_cache; DELETE FROM notebook_notes_cache; DELETE FROM notebook_folders_cache; DELETE FROM issues_cache; DELETE FROM issues_fts; INSERT INTO issues_fts(issues_fts) VALUES('rebuild');";
);

pub struct SqliteLocalStore {
    conn: Mutex<Connection>,
    pending_fts_evictions: AtomicUsize,
}

macro_rules! sql_methods {
    ($($vis:vis fn $n:ident($($a:tt)*) -> $r:ty => $b:expr;)*) => { $($vis fn $n($($a)*) -> $r { $b })* };
}

impl SqliteLocalStore {
    pub fn open(path: &Path) -> CoreResult<Self> {
        #[cfg(unix)]
        let ioe = |e: std::io::Error| CoreError::Storage(e.to_string());
        #[cfg(unix)]
        {
            use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
            // Pre-create the database file with 0o600 BEFORE SQLite opens it (M44)
            // so there is no creation-time window where cache data is world-readable.
            std::fs::OpenOptions::new()
                .create(true)
                .write(true)
                .truncate(false)
                .mode(0o600)
                .open(path)
                .map_err(ioe)?;
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)).map_err(ioe)?;
        }
        let store = Self::init(Connection::open(path).map_err(se)?)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let restrict = |p: &Path| -> CoreResult<()> {
                if p.exists() {
                    std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o600))
                        .map_err(ioe)?;
                }
                Ok(())
            };
            restrict(path)?;
            let mut wal = path.as_os_str().to_os_string();
            wal.push("-wal");
            restrict(Path::new(&wal))?;
            let mut shm = path.as_os_str().to_os_string();
            shm.push("-shm");
            restrict(Path::new(&shm))?;
        }
        Ok(store)
    }

    pub fn open_in_memory() -> CoreResult<Self> {
        Self::init(Connection::open_in_memory().map_err(se)?)
    }

    fn init(mut c: Connection) -> CoreResult<Self> {
        c.execute_batch(S_PRAGMAS).map_err(se)?;
        let ver = c
            .query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))
            .map_err(se)?;
        if ver >= 8 {
            return Ok(Self {
                conn: Mutex::new(c),
                pending_fts_evictions: AtomicUsize::new(0),
            });
        }
        {
            let tx = c
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(se)?;
            let locked_ver = tx
                .query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))
                .map_err(se)?;
            if locked_ver < 8 {
                tx.execute_batch(S_SCHEMA).map_err(se)?;
                if !has_col(&tx, "channels", "sort_index")? {
                    tx.execute_batch(S_UPG_CH_SORT).map_err(se)?;
                }
                tx.execute(S_IDX_CH_SORT, []).map_err(se)?;
                if !has_col(&tx, "outbox", "channel_id")? {
                    tx.execute_batch(S_UPG_OB).map_err(se)?;
                }
                tx.execute(S_IDX_OB, []).map_err(se)?;
                if has_col(&tx, "messages_fts", "message_id")? {
                    tx.execute_batch(S_UPG_FTS).map_err(se)?;
                }
                tx.execute_batch(S_UPG_TOMBSTONES).map_err(se)?;
                tx.execute_batch(S_IDX_MSG_EXTRA).map_err(se)?;
                tx.execute_batch(S_UPG_NOTEBOOK).map_err(se)?;
                tx.execute_batch(S_UPG_ISSUES).map_err(se)?;
                tx.execute_batch("PRAGMA user_version = 8;").map_err(se)?;
            }
            tx.commit().map_err(se)?;
        }
        Ok(Self {
            conn: Mutex::new(c),
            pending_fts_evictions: AtomicUsize::new(0),
        })
    }

    fn lock(&self) -> CoreResult<MutexGuard<'_, Connection>> {
        self.conn
            .lock()
            .map_err(|_| CoreError::Storage("sqlite mutex poisoned".into()))
    }
    fn with_tx<T>(&self, f: impl FnOnce(&Transaction<'_>) -> CoreResult<T>) -> CoreResult<T> {
        let mut c = self.lock()?;
        let tx = c.transaction().map_err(se)?;
        let out = f(&tx)?;
        tx.commit().map_err(se)?;
        Ok(out)
    }
    fn exec<P: Params>(&self, sql: &str, p: P) -> CoreResult<()> {
        let c = self.lock()?;
        prep(&c, sql)?.execute(p).map_err(se).map(|_| ())
    }
    fn q_opt<P: Params>(&self, sql: &str, p: P) -> CoreResult<Option<String>> {
        let c = self.lock()?;
        prep(&c, sql)?
            .query_row(p, |r| r.get(0))
            .optional()
            .map_err(se)
    }
    fn q_json<T: DeserializeOwned, P: Params>(&self, sql: &str, p: P) -> CoreResult<Vec<T>> {
        let raw: Vec<String> = {
            let c = self.lock()?;
            let mut s = prep(&c, sql)?;
            let rows = s.query_map(p, |r| r.get(0)).map_err(se)?;
            rows.collect::<Result<_, _>>().map_err(se)?
        };
        raw.into_iter()
            .map(|j| serde_json::from_str(&j).map_err(pe))
            .collect()
    }
    fn batch4<T>(
        &self,
        items: &[T],
        sql: &str,
        f: impl Fn(&T) -> CoreResult<(String, String, String, String)>,
    ) -> CoreResult<()> {
        if items.is_empty() {
            return Ok(());
        }
        let rows: Vec<_> = items.iter().map(f).collect::<CoreResult<_>>()?;
        self.with_tx(|tx| {
            let mut s = prep(tx, sql)?;
            for (a, b, c, d) in &rows {
                s.execute(params![a, b, c, d]).map_err(se)?;
            }
            Ok(())
        })
    }
    fn delete_channel_data_tx(tx: &Transaction<'_>, cid_str: &str) -> CoreResult<bool> {
        let rids: Vec<i64> = {
            let mut s = prep(
                tx,
                "SELECT rowid FROM messages WHERE channel_id=?1 AND body_text!=''",
            )?;
            let rows = s.query_map(params![cid_str], |r| r.get(0)).map_err(se)?;
            rows.collect::<Result<_, _>>().map_err(se)?
        };
        if !rids.is_empty() {
            let mut df = prep(tx, S_DEL_FTS)?;
            for r in &rids {
                df.execute(params![r]).map_err(se)?;
            }
        }
        prep(tx, "DELETE FROM messages WHERE channel_id=?1")?
            .execute(params![cid_str])
            .map_err(se)?;
        prep(tx, "DELETE FROM drafts WHERE channel_id=?1")?
            .execute(params![cid_str])
            .map_err(se)?;
        prep(tx, "DELETE FROM outbox WHERE channel_id=?1")?
            .execute(params![cid_str])
            .map_err(se)?;
        prep(tx, "DELETE FROM channels WHERE id=?1")?
            .execute(params![cid_str])
            .map_err(se)?;
        Ok(!rids.is_empty())
    }
}

impl LocalStore for SqliteLocalStore {
    sql_methods! {
        fn upsert_channels(&self, chs: &[ChannelDto]) -> CoreResult<()> => {
            if chs.is_empty() {
                return Ok(());
            }
            if chs.len() == 1 {
                let c = &chs[0];
                return self.exec(S_UP_CH_KEEP, params![c.id.to_string(), c.workspace_id.to_string(), c.name.as_str(), to_json(c)?]);
            }
            let rows: Vec<_> = chs
                .iter()
                .enumerate()
                .map(|(idx, c)| Ok((c.id.to_string(), c.workspace_id.to_string(), c.name.clone(), usize_to_i64(idx), to_json(c)?)))
                .collect::<CoreResult<_>>()?;
            self.with_tx(|tx| {
                let mut s = prep(tx, S_UP_CH)?;
                for (id, w, name, idx, json) in &rows {
                    s.execute(params![id, w, name, idx, json]).map_err(se)?;
                }
                Ok(())
            })
        };
        fn purge_channel(&self, ch: Uuid) -> CoreResult<()> => {
            let cid = ch.to_string();
            let compacted = self.with_tx(|tx| {
                let fts_deleted = Self::delete_channel_data_tx(tx, &cid)?;
                if fts_deleted {
                    prep(tx, S_OPTIMIZE_FTS)?.execute([]).map_err(se)?;
                }
                Ok(fts_deleted)
            })?;
            if compacted {
                self.pending_fts_evictions.store(0, Ordering::Relaxed);
            }
            Ok(())
        };
        fn remove_channel_listing(&self, ch: Uuid) -> CoreResult<()> => {
            self.exec("DELETE FROM channels WHERE id=?1", params![ch.to_string()])
        };
        fn clear_channel_messages_up_to(&self, ch: Uuid, max_seq: i64) -> CoreResult<()> => {
            let cid = ch.to_string();
            let compacted = self.with_tx(|tx| {
                let rids: Vec<i64> = {
                    let mut s = prep(tx, "SELECT rowid FROM messages WHERE channel_id=?1 AND seq<=?2 AND body_text!=''")?;
                    let rows = s.query_map(params![&cid, max_seq], |r| r.get(0)).map_err(se)?;
                    rows.collect::<Result<_, _>>().map_err(se)?
                };
                if !rids.is_empty() {
                    let mut df = prep(tx, S_DEL_FTS)?;
                    for r in &rids {
                        df.execute(params![r]).map_err(se)?;
                    }
                    prep(tx, S_OPTIMIZE_FTS)?.execute([]).map_err(se)?;
                }
                prep(tx, "DELETE FROM messages WHERE channel_id=?1 AND seq<=?2")?
                    .execute(params![&cid, max_seq])
                    .map_err(se)?;
                let ch_json: Option<String> = prep(tx, "SELECT payload_json FROM channels WHERE id=?1")?
                    .query_row(params![&cid], |r| r.get(0))
                    .optional()
                    .map_err(se)?;
                if let Some(raw) = ch_json
                    && let Ok(mut dto) = serde_json::from_str::<ChannelDto>(&raw)
                {
                    let mut changed = false;
                    if max_seq > dto.cleared_before_seq {
                        dto.cleared_before_seq = max_seq;
                        changed = true;
                    }
                    if dto.last_seq <= dto.cleared_before_seq {
                        if dto.last_message_preview.is_some()
                            || dto.last_message_at.is_some()
                            || dto.unread_count != 0
                            || dto.unread_mention_count != 0
                        {
                            dto.last_message_preview = None;
                            dto.last_message_at = None;
                            dto.unread_count = 0;
                            dto.unread_mention_count = 0;
                            changed = true;
                        }
                    } else if dto
                        .last_message_preview
                        .as_ref()
                        .is_some_and(|p| p.seq <= dto.cleared_before_seq)
                    {
                        dto.last_message_preview = None;
                        changed = true;
                    }
                    if changed && let Ok(next) = to_json(&dto) {
                        prep(tx, "UPDATE channels SET payload_json=?1 WHERE id=?2")?
                            .execute(params![next, &cid])
                            .map_err(se)?;
                    }
                }
                Ok(!rids.is_empty())
            })?;
            if compacted {
                self.pending_fts_evictions.store(0, Ordering::Relaxed);
            }
            Ok(())
        };
        fn list_channels(&self, ws: Uuid) -> CoreResult<Vec<ChannelDto>> => self.q_json(S_LS_CH, params![ws.to_string()]);
        fn list_channel_messages(&self, ch: Uuid, lim: usize) -> CoreResult<Vec<MessageDto>> => self.q_json(S_LS_MSG, params![ch.to_string(), usize_to_i64(lim)]);
        fn list_all_channel_messages(&self, ch: Uuid) -> CoreResult<Vec<MessageDto>> => self.q_json("SELECT payload_json FROM messages WHERE channel_id=?1 ORDER BY seq ASC", params![ch.to_string()]);
        fn list_thread_replies(&self, parent_id: Uuid, lim: usize) -> CoreResult<Vec<MessageDto>> => self.q_json(S_LS_REPLIES, params![parent_id.to_string(), usize_to_i64(lim)]);
        fn checkpoint_wal(&self, truncate: bool) -> CoreResult<()> => {
            let c = self.lock()?;
            if truncate && self.pending_fts_evictions.load(Ordering::Relaxed) > 0 {
                prep(&c, S_OPTIMIZE_FTS)?.execute([]).map_err(se)?;
                self.pending_fts_evictions.store(0, Ordering::Relaxed);
            }
            let sql = if truncate {
                "PRAGMA wal_checkpoint(TRUNCATE);"
            } else {
                "PRAGMA wal_checkpoint(PASSIVE);"
            };
            c.execute_batch(sql).map_err(se)
        };
        fn enqueue_outbox(&self, e: &OutboxEntry) -> CoreResult<()> => self.enqueue_outbox_batch(std::slice::from_ref(e));
        fn enqueue_outbox_batch(&self, es: &[OutboxEntry]) -> CoreResult<()> => self.batch4(es, S_UP_OB, |e| Ok((e.client_msg_id.to_string(), e.channel_id.to_string(), e.created_at.to_rfc3339(), to_json(e)?)));
        fn list_outbox(&self) -> CoreResult<Vec<OutboxEntry>> => self.q_json(S_LS_OB, []);
        fn list_outbox_for_channel(&self, ch: Uuid) -> CoreResult<Vec<OutboxEntry>> => self.q_json(S_LS_OB_CH, params![ch.to_string()]);
        fn remove_outbox(&self, cid: Uuid) -> CoreResult<()> => self.exec("DELETE FROM outbox WHERE client_msg_id=?1", params![cid.to_string()]);
        fn count_outbox(&self) -> CoreResult<usize> => { let c = self.lock()?; Ok(prep(&c, "SELECT COUNT(*) FROM outbox")?.query_row([], |r| r.get::<_, i64>(0)).map_err(se)?.max(0) as usize) };
        fn save_draft(&self, d: &LocalDraftRecord) -> CoreResult<()> => self.exec(S_UP_DR, params![d.channel_id.to_string(), to_json(d)?]);
        fn load_draft(&self, ch: Uuid) -> CoreResult<Option<LocalDraftRecord>> => self.q_opt("SELECT payload_json FROM drafts WHERE channel_id=?1", params![ch.to_string()])?.map(|j| serde_json::from_str(&j).map_err(pe)).transpose();
        fn delete_draft(&self, ch: Uuid) -> CoreResult<()> => self.exec("DELETE FROM drafts WHERE channel_id=?1", params![ch.to_string()]);
        fn set_preference(&self, k: &str, v: &str) -> CoreResult<()> => self.exec(S_UP_PREF, params![k, v]);
        fn get_preference(&self, k: &str) -> CoreResult<Option<String>> => self.q_opt("SELECT value FROM preferences WHERE key=?1", params![k]);
        fn save_notebook_vault(&self, uid: Uuid, v: &NotebookVaultDto) -> CoreResult<()> => self.with_tx(|tx| {
            let uid_s = uid.to_string();
            let existing: Option<NotebookVaultDto> = prep(tx, "SELECT payload_json FROM notebook_vault_cache WHERE user_id=?1")?
                .query_row(params![&uid_s], |r| r.get::<_, String>(0))
                .optional()
                .map_err(se)?
                .and_then(|j| serde_json::from_str(&j).ok());
            // Security (S4-2): Never overwrite cached vault with a lower vault_version for the same key_fingerprint.
            if let Some(prev) = existing
                && prev.key_fingerprint == v.key_fingerprint
                && v.vault_version < prev.vault_version
            {
                return Ok(());
            }
            prep(tx, S_UP_NB_VAULT)?.execute(params![uid_s, to_json(v)?]).map_err(se)?;
            Ok(())
        });
        fn load_notebook_vault(&self, uid: Uuid) -> CoreResult<Option<NotebookVaultDto>> => self.q_opt("SELECT payload_json FROM notebook_vault_cache WHERE user_id=?1", params![uid.to_string()])?.map(|j| serde_json::from_str(&j).map_err(pe)).transpose();
        fn upsert_notebook_notes(&self, notes: &[NotebookNoteDto]) -> CoreResult<()> => self.batch4(notes, S_UP_NB_NOTE, |n| Ok((n.id.to_string(), n.workspace_id.to_string(), n.updated_at.to_rfc3339(), to_json(n)?)));
        fn list_notebook_notes(&self, ws: Uuid) -> CoreResult<Vec<NotebookNoteDto>> => self.q_json(S_LS_NB_NOTES, params![ws.to_string()]);
        fn delete_notebook_note(&self, id: Uuid) -> CoreResult<()> => self.exec("DELETE FROM notebook_notes_cache WHERE id=?1", params![id.to_string()]);
        fn upsert_notebook_folders(&self, folders: &[NotebookFolderDto]) -> CoreResult<()> => self.batch4(folders, S_UP_NB_FOLDER, |f| Ok((f.id.to_string(), f.workspace_id.to_string(), f.sort_order.to_string(), to_json(f)?)));
        fn list_notebook_folders(&self, ws: Uuid) -> CoreResult<Vec<NotebookFolderDto>> => self.q_json(S_LS_NB_FOLDERS, params![ws.to_string()]);
        fn delete_notebook_folder(&self, id: Uuid) -> CoreResult<()> => self.exec("DELETE FROM notebook_folders_cache WHERE id=?1", params![id.to_string()]);
        fn purge_workspace_notebook_cache(&self, ws: Uuid) -> CoreResult<()> => self.with_tx(|tx| {
            let ws_s = ws.to_string();
            prep(tx, "DELETE FROM notebook_notes_cache WHERE workspace_id=?1")?.execute(params![&ws_s]).map_err(se)?;
            prep(tx, "DELETE FROM notebook_folders_cache WHERE workspace_id=?1")?.execute(params![&ws_s]).map_err(se)?;
            Ok(())
        });
        fn replace_notebook_workspace_cache(
            &self,
            ws: Uuid,
            notes: &[NotebookNoteDto],
            folders: &[NotebookFolderDto],
        ) -> CoreResult<()> => self.with_tx(|tx| {
            let ws_s = ws.to_string();
            prep(tx, "DELETE FROM notebook_notes_cache WHERE workspace_id=?1")?.execute(params![&ws_s]).map_err(se)?;
            prep(tx, "DELETE FROM notebook_folders_cache WHERE workspace_id=?1")?.execute(params![&ws_s]).map_err(se)?;
            if !notes.is_empty() {
                let mut st = prep(tx, S_UP_NB_NOTE)?;
                for n in notes {
                    st.execute(params![n.id.to_string(), n.workspace_id.to_string(), n.updated_at.to_rfc3339(), to_json(n)?]).map_err(se)?;
                }
            }
            if !folders.is_empty() {
                let mut st = prep(tx, S_UP_NB_FOLDER)?;
                for f in folders {
                    st.execute(params![f.id.to_string(), f.workspace_id.to_string(), f.sort_order.to_string(), to_json(f)?]).map_err(se)?;
                }
            }
            Ok(())
        });
        fn replace_notebook_notes_cache(
            &self,
            ws: Uuid,
            notes: &[NotebookNoteDto],
        ) -> CoreResult<()> => self.with_tx(|tx| {
            let ws_s = ws.to_string();
            prep(tx, "DELETE FROM notebook_notes_cache WHERE workspace_id=?1")?.execute(params![&ws_s]).map_err(se)?;
            if !notes.is_empty() {
                let mut st = prep(tx, S_UP_NB_NOTE)?;
                for n in notes {
                    st.execute(params![n.id.to_string(), n.workspace_id.to_string(), n.updated_at.to_rfc3339(), to_json(n)?]).map_err(se)?;
                }
            }
            Ok(())
        });
        fn replace_notebook_folders_cache(
            &self,
            ws: Uuid,
            folders: &[NotebookFolderDto],
        ) -> CoreResult<()> => self.with_tx(|tx| {
            let ws_s = ws.to_string();
            prep(tx, "DELETE FROM notebook_folders_cache WHERE workspace_id=?1")?.execute(params![&ws_s]).map_err(se)?;
            if !folders.is_empty() {
                let mut st = prep(tx, S_UP_NB_FOLDER)?;
                for f in folders {
                    st.execute(params![f.id.to_string(), f.workspace_id.to_string(), f.sort_order.to_string(), to_json(f)?]).map_err(se)?;
                }
            }
            Ok(())
        });
        fn clear_notebook_cache(&self) -> CoreResult<()> => self.with_tx(|tx| tx.execute_batch(S_CLEAR_NB).map_err(se));
        fn upsert_issues_cache(&self, issues: &[IssueDto]) -> CoreResult<()> => self.with_tx(|tx| {
            for iss in issues {
                let id_s = iss.id.to_string();
                let search = format!(
                    "{} {} {} {} {} {}",
                    iss.key,
                    iss.title,
                    iss.description,
                    iss.source_label.as_deref().unwrap_or(""),
                    iss.source_quote.as_deref().unwrap_or(""),
                    iss.labels.join(" ")
                );
                if let Some(old_rowid) = prep(tx, "SELECT rowid FROM issues_cache WHERE id=?1")?.query_row(params![&id_s], |r| r.get::<_, i64>(0)).optional().map_err(se)? {
                    prep(tx, "DELETE FROM issues_fts WHERE rowid=?1")?.execute(params![old_rowid]).map_err(se)?;
                }
                let rowid: i64 = prep(tx, S_UP_ISSUE)?.query_row(
                    params![&id_s, iss.workspace_id.to_string(), &iss.key, iss.updated_at.to_rfc3339(), &search, to_json(iss)?],
                    |r| r.get(0),
                ).map_err(se)?;
                prep(tx, "INSERT INTO issues_fts(rowid,search_text) VALUES(?1,?2)")?.execute(params![rowid, &search]).map_err(se)?;
            }
            Ok(())
        });
        fn list_cached_issues(&self, ws: Uuid) -> CoreResult<Vec<IssueDto>> => self.q_json(S_LS_ISSUES, params![ws.to_string()]);
        fn search_cached_issues(&self, ws: Uuid, query: &str, limit: usize) -> CoreResult<Vec<IssueDto>> => {
            let trimmed = query.trim();
            if trimmed.is_empty() {
                let mut all = self.list_cached_issues(ws)?;
                all.truncate(limit);
                return Ok(all);
            }
            let fts_q: String = trimmed
                .split_whitespace()
                .map(|w| format!("\"{}\"*", w.replace('"', "")))
                .collect::<Vec<_>>()
                .join(" ");
            match self.q_json(S_SRCH_ISSUES, params![ws.to_string(), fts_q, usize_to_i64(limit)]) {
                Ok(v) if !v.is_empty() => Ok(v),
                _ => {
                    let lc = trimmed.to_ascii_lowercase();
                    let mut out: Vec<IssueDto> = self.list_cached_issues(ws)?
                        .into_iter()
                        .filter(|i| {
                            i.key.to_ascii_lowercase().contains(&lc)
                                || i.title.to_ascii_lowercase().contains(&lc)
                                || i.description.to_ascii_lowercase().contains(&lc)
                                || i.source_label
                                    .as_deref()
                                    .is_some_and(|s| s.to_ascii_lowercase().contains(&lc))
                                || i.source_quote
                                    .as_deref()
                                    .is_some_and(|s| s.to_ascii_lowercase().contains(&lc))
                                || i.labels.iter().any(|l| l.to_ascii_lowercase().contains(&lc))
                        })
                        .collect();
                    out.truncate(limit);
                    Ok(out)
                }
            }
        };
        fn delete_cached_issue(&self, id: Uuid) -> CoreResult<()> => self.with_tx(|tx| {
            let id_s = id.to_string();
            if let Some(old_rowid) = prep(tx, "SELECT rowid FROM issues_cache WHERE id=?1")?.query_row(params![&id_s], |r| r.get::<_, i64>(0)).optional().map_err(se)? {
                prep(tx, "DELETE FROM issues_fts WHERE rowid=?1")?.execute(params![old_rowid]).map_err(se)?;
                prep(tx, "DELETE FROM issues_cache WHERE rowid=?1")?.execute(params![old_rowid]).map_err(se)?;
            }
            Ok(())
        });
        fn replace_workspace_issues_cache(&self, ws: Uuid, issues: &[IssueDto]) -> CoreResult<()> => self.with_tx(|tx| {
            let ws_s = ws.to_string();
            let old_rows: Vec<i64> = {
                let mut st = prep(tx, "SELECT rowid FROM issues_cache WHERE workspace_id=?1")?;
                let rows = st.query_map(params![&ws_s], |r| r.get(0)).map_err(se)?;
                rows.collect::<Result<_, _>>().map_err(se)?
            };
            for rid in old_rows {
                prep(tx, "DELETE FROM issues_fts WHERE rowid=?1")?.execute(params![rid]).map_err(se)?;
            }
            prep(tx, "DELETE FROM issues_cache WHERE workspace_id=?1")?.execute(params![&ws_s]).map_err(se)?;
            for iss in issues {
                let search = format!(
                    "{} {} {} {} {} {}",
                    iss.key,
                    iss.title,
                    iss.description,
                    iss.source_label.as_deref().unwrap_or(""),
                    iss.source_quote.as_deref().unwrap_or(""),
                    iss.labels.join(" ")
                );
                let rowid: i64 = prep(tx, S_UP_ISSUE)?.query_row(
                    params![iss.id.to_string(), &ws_s, &iss.key, iss.updated_at.to_rfc3339(), &search, to_json(iss)?],
                    |r| r.get(0),
                ).map_err(se)?;
                prep(tx, "INSERT INTO issues_fts(rowid,search_text) VALUES(?1,?2)")?.execute(params![rowid, &search]).map_err(se)?;
            }
            Ok(())
        });
        fn clear_issues_cache(&self) -> CoreResult<()> => self.with_tx(|tx| tx.execute_batch(S_CLEAR_ISSUES).map_err(se));
        fn search_local_messages(&self, ws: Option<Uuid>, q: &str, lim: usize) -> CoreResult<Vec<MessageDto>> => {
            let t = q.trim();
            if t.is_empty() || lim == 0 {
                Ok(Vec::new())
            } else {
                let ws_s = ws.map(|id| id.to_string());
                self.q_json(
                    S_SRCH,
                    params![
                        ws_s,
                        format!("\"{}\"", t.replace('"', "\"\"")),
                        usize_to_i64(lim)
                    ],
                )
            }
        };
        fn clear_message_cache(&self) -> CoreResult<()> => {
            let mut c = self.lock()?;
            {
                let tx = c.transaction().map_err(se)?;
                tx.execute_batch(S_CLEAR_MSG_CACHE).map_err(se)?;
                tx.commit().map_err(se)?;
            }
            self.pending_fts_evictions.store(0, Ordering::Relaxed);
            c.execute_batch("VACUUM; PRAGMA wal_checkpoint(TRUNCATE);").map_err(se)
        };
        fn clear_all(&self) -> CoreResult<()> => {
            let mut c = self.lock()?;
            {
                let tx = c.transaction().map_err(se)?;
                tx.execute_batch(S_CLEAR).map_err(se)?;
                let user_mig_prefix = format!("{}.%", crate::legacy_migration::MIGRATION_PREF_KEY);
                tx.execute("DELETE FROM preferences WHERE key!=?1 AND key NOT LIKE ?2", params![crate::legacy_migration::MIGRATION_PREF_KEY, user_mig_prefix]).map_err(se)?;
                tx.commit().map_err(se)?;
            }
            self.pending_fts_evictions.store(0, Ordering::Relaxed);
            c.execute_batch("VACUUM; PRAGMA wal_checkpoint(TRUNCATE);").map_err(se)
        };
        fn reset_for_owner(&self, owner_pref_key: &str, owner_value: &str, adopted_pref_key: &str) -> CoreResult<()> => {
            let mut c = self.lock()?;
            {
                let tx = c.transaction().map_err(se)?;
                tx.execute_batch(S_CLEAR).map_err(se)?;
                let user_mig_prefix = format!("{}.%", crate::legacy_migration::MIGRATION_PREF_KEY);
                tx.execute("DELETE FROM preferences WHERE key!=?1 AND key NOT LIKE ?2", params![crate::legacy_migration::MIGRATION_PREF_KEY, user_mig_prefix]).map_err(se)?;
                prep(&tx, S_UP_PREF)?.execute(params![adopted_pref_key, "1"]).map_err(se)?;
                prep(&tx, S_UP_PREF)?.execute(params![owner_pref_key, owner_value]).map_err(se)?;
                tx.commit().map_err(se)?;
            }
            self.pending_fts_evictions.store(0, Ordering::Relaxed);
            c.execute_batch("VACUUM; PRAGMA wal_checkpoint(TRUNCATE);").map_err(se)
        };
    }

    fn sync_workspace_channels(&self, ws: Uuid, chs: &[ChannelDto]) -> CoreResult<Vec<Uuid>> {
        let ws_str = ws.to_string();
        let keep_rows: Vec<(Uuid, String, String, String, String)> = chs
            .iter()
            .filter(|c| c.workspace_id == ws)
            .map(|c| {
                Ok((
                    c.id,
                    c.id.to_string(),
                    c.workspace_id.to_string(),
                    c.name.clone(),
                    to_json(c)?,
                ))
            })
            .collect::<CoreResult<_>>()?;
        let keep_ids: std::collections::HashSet<Uuid> =
            keep_rows.iter().map(|(id, ..)| *id).collect();
        let (removed, compacted) = self.with_tx(|tx| {
            let existing_ids: Vec<String> = {
                let mut s = prep(tx, "SELECT id FROM channels WHERE workspace_id=?1")?;
                let rows = s.query_map(params![&ws_str], |r| r.get(0)).map_err(se)?;
                rows.collect::<Result<_, _>>().map_err(se)?
            };
            let mut removed = Vec::new();
            let mut any_fts_deleted = false;
            for raw_id in existing_ids {
                let parsed = Uuid::parse_str(&raw_id).ok();
                if parsed.is_none_or(|id| !keep_ids.contains(&id)) {
                    if Self::delete_channel_data_tx(tx, &raw_id)? {
                        any_fts_deleted = true;
                    }
                    if let Some(id) = parsed {
                        removed.push(id);
                    }
                }
            }
            if any_fts_deleted {
                prep(tx, S_OPTIMIZE_FTS)?.execute([]).map_err(se)?;
            }
            if !keep_rows.is_empty() {
                let mut up = prep(tx, S_UP_CH)?;
                for (idx, (_, id, w, name, json)) in keep_rows.iter().enumerate() {
                    up.execute(params![id, w, name, usize_to_i64(idx), json])
                        .map_err(se)?;
                }
            }
            Ok((removed, any_fts_deleted))
        })?;
        if compacted {
            self.pending_fts_evictions.store(0, Ordering::Relaxed);
        }
        Ok(removed)
    }

    fn upsert_messages(&self, msgs: &[MessageDto]) -> CoreResult<()> {
        if msgs.is_empty() {
            return Ok(());
        }
        let rows: Vec<_> = msgs
            .iter()
            .map(|m| {
                let bt = m
                    .body
                    .get("search_text")
                    .and_then(|v| v.as_str())
                    .or_else(|| m.body.get("text").and_then(|v| v.as_str()))
                    .unwrap_or("");
                Ok((
                    m.id.to_string(),
                    m.channel_id.to_string(),
                    m.parent_id.map(|i| i.to_string()),
                    m.seq,
                    bt,
                    to_json(m)?,
                ))
            })
            .collect::<CoreResult<_>>()?;
        let compacted = self.with_tx(|tx| {
            let (mut ex, mut up) = (prep(tx, S_EX_MSG)?, prep(tx, S_UP_MSG)?);
            let (mut df, mut inf) = (prep(tx, S_DEL_FTS)?, prep(tx, S_INS_FTS)?);
            let mut fts_deleted = false;
            let mut is_del = prep(
                tx,
                "SELECT 1 FROM deleted_message_tombstones WHERE message_id=?1",
            )?;
            for (id, ch, pid, seq, bt, json) in &rows {
                let id_deleted = is_del
                    .query_row(params![id], |_| Ok(()))
                    .optional()
                    .map_err(se)?
                    .is_some();
                let parent_deleted = match pid.as_deref() {
                    Some(p) => is_del
                        .query_row(params![p], |_| Ok(()))
                        .optional()
                        .map_err(se)?
                        .is_some(),
                    None => false,
                };
                if id_deleted || parent_deleted {
                    continue;
                }
                let prev: Option<(i64, String, String)> = ex
                    .query_row(params![id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
                    .optional()
                    .map_err(se)?;
                if prev
                    .as_ref()
                    .is_some_and(|(_, pb, pj)| pj == json && pb == bt)
                {
                    continue;
                }
                let rid: i64 = up
                    .query_row(params![id, ch, pid, seq, bt, json], |r| r.get(0))
                    .map_err(se)?;
                if prev.as_ref().is_none_or(|(_, pb, _)| pb != bt) {
                    if prev.as_ref().is_some_and(|(_, pb, _)| !pb.is_empty()) {
                        df.execute(params![rid]).map_err(se)?;
                        fts_deleted = true;
                    }
                    if !bt.is_empty() {
                        inf.execute(params![rid, bt]).map_err(se)?;
                    }
                }
            }
            if fts_deleted {
                prep(tx, S_OPTIMIZE_FTS)?.execute([]).map_err(se)?;
            }
            Ok(fts_deleted)
        })?;
        if compacted {
            self.pending_fts_evictions.store(0, Ordering::Relaxed);
        }
        Ok(())
    }

    fn delete_message(&self, message_id: Uuid) -> CoreResult<()> {
        let mid_str = message_id.to_string();
        let now_ts = chrono::Utc::now().timestamp();
        let compacted = self.with_tx(|tx| {
            let rows: Vec<(i64, String, bool, String, i64, Option<String>)> = {
                let mut s = prep(
                    tx,
                    "SELECT rowid, id, body_text != '', channel_id, seq, parent_id FROM messages WHERE id=?1 OR parent_id=?1",
                )?;
                let iter = s
                    .query_map(params![&mid_str], |r| {
                        Ok((
                            r.get(0)?,
                            r.get(1)?,
                            r.get::<_, i64>(2)? != 0,
                            r.get(3)?,
                            r.get(4)?,
                            r.get(5)?,
                        ))
                    })
                    .map_err(se)?;
                iter.collect::<Result<_, _>>().map_err(se)?
            };
            let (mut df, mut dm) = (prep(tx, S_DEL_FTS)?, prep(tx, S_DEL_MSG)?);
            let mut ins_tomb = prep(
                tx,
                "INSERT OR IGNORE INTO deleted_message_tombstones(message_id,deleted_at) VALUES(?1,?2)",
            )?;
            ins_tomb.execute(params![&mid_str, now_ts]).map_err(se)?;
            let mut any_fts_deleted = false;
            let mut deleted_root_seqs: Vec<(String, i64)> = Vec::new();
            for (rid, id_str, has_fts, ch_id, seq, parent_id) in &rows {
                if *has_fts {
                    df.execute(params![rid]).map_err(se)?;
                    any_fts_deleted = true;
                }
                dm.execute(params![rid]).map_err(se)?;
                ins_tomb.execute(params![id_str, now_ts]).map_err(se)?;
                if parent_id.is_none() && *seq > 0 {
                    deleted_root_seqs.push((ch_id.clone(), *seq));
                }
            }
            for (ch_id, del_seq) in deleted_root_seqs {
                let ch_json: Option<String> = prep(tx, "SELECT payload_json FROM channels WHERE id=?1")?
                    .query_row(params![&ch_id], |r| r.get(0))
                    .optional()
                    .map_err(se)?;
                if let Some(raw) = ch_json
                    && let Ok(mut dto) = serde_json::from_str::<ChannelDto>(&raw)
                    && dto
                        .last_message_preview
                        .as_ref()
                        .is_some_and(|p| p.seq == del_seq)
                {
                    dto.last_message_preview = None;
                    if let Ok(next) = to_json(&dto) {
                        prep(tx, "UPDATE channels SET payload_json=?1 WHERE id=?2")?
                            .execute(params![next, &ch_id])
                            .map_err(se)?;
                    }
                }
            }
            if any_fts_deleted {
                // Physically purge deleted terms from FTS5 `messages_fts_data` segments so
                // deleted message words cannot persist in the SQLite database file.
                prep(tx, S_OPTIMIZE_FTS)?.execute([]).map_err(se)?;
            }
            prep(
                tx,
                "DELETE FROM deleted_message_tombstones WHERE rowid NOT IN (SELECT rowid FROM deleted_message_tombstones ORDER BY rowid DESC LIMIT 2048)",
            )?
            .execute([])
            .map_err(se)?;
            Ok(any_fts_deleted)
        })?;
        if compacted {
            self.pending_fts_evictions.store(0, Ordering::Relaxed);
        }
        Ok(())
    }

    fn list_deleted_message_ids(&self) -> CoreResult<Vec<Uuid>> {
        let c = self.lock()?;
        // Keep the newest 2048 tombstones but return them oldest → newest, so callers
        // inserting into a bounded FIFO evict the oldest entries, not the newest.
        let mut s = prep(
            &c,
            "SELECT message_id FROM (SELECT rowid AS r, message_id FROM deleted_message_tombstones \
             ORDER BY rowid DESC LIMIT 2048) ORDER BY r ASC",
        )?;
        let rows: Vec<String> = s
            .query_map([], |r| r.get::<_, String>(0))
            .map_err(se)?
            .collect::<Result<_, _>>()
            .map_err(se)?;
        Ok(rows
            .into_iter()
            .filter_map(|raw| Uuid::parse_str(&raw).ok())
            .collect())
    }

    fn is_message_deleted(&self, message_id: Uuid) -> CoreResult<bool> {
        let c = self.lock()?;
        Ok(prep(
            &c,
            "SELECT 1 FROM deleted_message_tombstones WHERE message_id=?1",
        )?
        .query_row(params![message_id.to_string()], |_| Ok(()))
        .optional()
        .map_err(se)?
        .is_some())
    }

    fn has_any_user_data(&self) -> CoreResult<bool> {
        let c = self.lock()?;
        let user_mig_prefix = format!("{}.%", crate::LEGACY_MIGRATION_PREF_KEY);
        let has: i64 = prep(
            &c,
            "SELECT (EXISTS(SELECT 1 FROM messages) OR EXISTS(SELECT 1 FROM drafts) OR EXISTS(SELECT 1 FROM outbox) OR EXISTS(SELECT 1 FROM channels) OR EXISTS(SELECT 1 FROM notebook_vault_cache) OR EXISTS(SELECT 1 FROM notebook_notes_cache) OR EXISTS(SELECT 1 FROM notebook_folders_cache) OR EXISTS(SELECT 1 FROM issues_cache) OR EXISTS(SELECT 1 FROM preferences WHERE key NOT IN (?1, ?2) AND key NOT LIKE ?3 AND value != ''))",
        )?
        .query_row(
            params![
                crate::LEGACY_MIGRATION_PREF_KEY,
                crate::KEYCHAIN_UNSYNCED_REFRESH_PREF_KEY,
                user_mig_prefix
            ],
            |r| r.get(0),
        )
        .map_err(se)?;
        Ok(has != 0)
    }

    fn prune_channel_messages(&self, ch: Uuid, keep: usize) -> CoreResult<usize> {
        let prev_pending = self.pending_fts_evictions.load(Ordering::Relaxed);
        let (pruned, compacted) = self.with_tx(|tx| {
            let ch_s = ch.to_string();
            let mut s = prep(tx, S_PRUNE)?;
            let roots: Vec<(i64, String)> = s
                .query_map(params![&ch_s, usize_to_i64(keep)], |r| {
                    Ok((r.get(0)?, r.get(1)?))
                })
                .map_err(se)?
                .collect::<Result<_, _>>()
                .map_err(se)?;
            let mut rids_to_del: Vec<i64> = Vec::with_capacity(roots.len());
            if !roots.is_empty() {
                let mut sr = prep(tx, S_PRUNE_REPLIES)?;
                for (rowid, root_id) in &roots {
                    rids_to_del.push(*rowid);
                    let child_rids: Vec<i64> = sr
                        .query_map(params![&ch_s, root_id], |r| r.get(0))
                        .map_err(se)?
                        .collect::<Result<_, _>>()
                        .map_err(se)?;
                    rids_to_del.extend(child_rids);
                }
            }
            if !rids_to_del.is_empty() {
                let (mut df, mut dm) = (prep(tx, S_DEL_FTS)?, prep(tx, S_DEL_MSG)?);
                for r in &rids_to_del {
                    df.execute(params![r]).map_err(se)?;
                    dm.execute(params![r]).map_err(se)?;
                }
            }
            // Also prune any orphaned replies whose parent root was previously evicted.
            let orphan_rids: Vec<i64> = prep(tx, S_PRUNE_ORPHAN_REPLIES)?
                .query_map(params![&ch_s], |r| r.get(0))
                .map_err(se)?
                .collect::<Result<_, _>>()
                .map_err(se)?;
            if !orphan_rids.is_empty() {
                let (mut df, mut dm) = (prep(tx, S_DEL_FTS)?, prep(tx, S_DEL_MSG)?);
                for r in &orphan_rids {
                    df.execute(params![r]).map_err(se)?;
                    dm.execute(params![r]).map_err(se)?;
                }
            }
            let total_pruned = rids_to_del.len() + orphan_rids.len();
            // Throttle FTS5 compaction on rolling cache evictions so 1-row evictions in
            // 1,000-message channels do not rewrite the full-DB inverted index on every message.
            let did_compact = if total_pruned > 0
                && prev_pending.saturating_add(total_pruned) >= FTS_PRUNE_COMPACT_THRESHOLD
            {
                prep(tx, S_OPTIMIZE_FTS)?.execute([]).map_err(se)?;
                true
            } else {
                false
            };
            Ok((total_pruned, did_compact))
        })?;
        if compacted {
            self.pending_fts_evictions.store(0, Ordering::Relaxed);
        } else if pruned > 0 {
            self.pending_fts_evictions
                .fetch_add(pruned, Ordering::Relaxed);
        }
        Ok(pruned)
    }

    fn adopt_outbox_owner(&self, owner: Uuid) -> CoreResult<usize> {
        self.with_tx(|tx| {
            let raw: Vec<String> = prep(tx, S_LS_OB)?
                .query_map([], |r| r.get(0))
                .map_err(se)?
                .collect::<Result<_, _>>()
                .map_err(se)?;
            let (mut upd, mut n) = (prep(tx, S_ADOPT_OB)?, 0usize);
            for j in raw {
                let mut e: OutboxEntry = serde_json::from_str(&j).map_err(pe)?;
                if e.user_id.is_none() {
                    e.user_id = Some(owner);
                    upd.execute(params![
                        e.client_msg_id.to_string(),
                        e.channel_id.to_string(),
                        to_json(&e)?
                    ])
                    .map_err(se)?;
                    n += 1;
                }
            }
            Ok(n)
        })
    }

    fn seed_drafts_if_absent(&self, drafts: &[LocalDraftRecord]) -> CoreResult<Vec<Uuid>> {
        if drafts.is_empty() {
            return Ok(Vec::new());
        }
        let rows: Vec<_> = drafts
            .iter()
            .map(|d| Ok((d.channel_id, d.channel_id.to_string(), to_json(d)?)))
            .collect::<CoreResult<_>>()?;
        self.with_tx(|tx| {
            let (mut s, mut out) = (prep(tx, S_SEED_DR)?, Vec::new());
            for (cid, cs, json) in &rows {
                if s.execute(params![cs, json]).map_err(se)? > 0 {
                    out.push(*cid);
                }
            }
            Ok(out)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Utc;

    #[test]
    fn sqlite_wal_fts5_roundtrips_outbox_drafts_and_local_search() {
        let store = SqliteLocalStore::open_in_memory().expect("in-memory sqlite");
        let ch = Uuid::new_v4();
        let msg_id = Uuid::new_v4();
        let now = Utc::now();

        let msg = MessageDto {
            id: msg_id,
            channel_id: ch,
            parent_id: None,
            sender_id: Uuid::new_v4(),
            sender_name: "Alice".into(),
            webhook: false,
            seq: 42,
            body: serde_json::json!({"text": "Quiet Precision local SQLite FTS5 test"}),
            client_msg_id: Uuid::new_v4(),
            created_at: now,
            edited_at: None,
            reactions: Vec::new(),
            mentions: Vec::new(),
            reply_count: 0,
            rank: None,
            pinned: false,
            saved: false,
        };
        store.upsert_messages(&[msg]).unwrap();
        let hits = store.search_local_messages(None, "FTS5", 10).unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].id, msg_id);

        let entry = OutboxEntry {
            client_msg_id: Uuid::new_v4(),
            user_id: Some(Uuid::new_v4()),
            channel_id: ch,
            parent_id: None,
            text: "queued offline message".into(),
            attachments: Vec::new(),
            mention_user_ids: Vec::new(),
            reply_to_message_id: None,
            created_at: now,
            attempts: 0,
        };
        store.enqueue_outbox(&entry).unwrap();
        assert_eq!(store.list_outbox().unwrap().len(), 1);
        store.remove_outbox(entry.client_msg_id).unwrap();
        assert!(store.list_outbox().unwrap().is_empty());

        // clear_all() must wipe user data & ordinary preferences while preserving MIGRATION_PREF_KEY
        store
            .set_preference(crate::LEGACY_MIGRATION_PREF_KEY, "1")
            .unwrap();
        store.set_preference("theme", "dark").unwrap();
        store.clear_all().unwrap();
        assert_eq!(
            store
                .get_preference(crate::LEGACY_MIGRATION_PREF_KEY)
                .unwrap()
                .as_deref(),
            Some("1")
        );
        assert_eq!(store.get_preference("theme").unwrap(), None);
        assert!(
            store
                .search_local_messages(None, "FTS5", 10)
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn sqlite_sync_workspace_channels_and_purge_remove_revoked_channel_data_and_fts() {
        let store = SqliteLocalStore::open_in_memory().expect("in-memory sqlite");
        let (ws1, ws2) = (Uuid::new_v4(), Uuid::new_v4());
        let (ch_keep, ch_revoked, ch_other_ws) = (Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4());
        let now = Utc::now();
        let mk_ch = |ws: Uuid, id: Uuid, name: &str| ChannelDto {
            id,
            workspace_id: ws,
            name: name.into(),
            topic: String::new(),
            kind: "private".into(),
            created_by: None,
            can_manage: false,
            is_default: false,
            last_seq: 1,
            last_read_seq: 1,
            unread_count: 0,
            unread_mention_count: 0,
            pinned_count: 0,
            last_message_at: None,
            last_message_preview: None,
            participants: Vec::new(),
            cleared_before_seq: 0,
            is_group_dm: false,
        };
        let mk_msg = |ch: Uuid, parent: Option<Uuid>, seq: i64, text: &str| MessageDto {
            id: Uuid::new_v4(),
            channel_id: ch,
            parent_id: parent,
            sender_id: Uuid::new_v4(),
            sender_name: "Alice".into(),
            webhook: false,
            seq,
            body: serde_json::json!({"text": text}),
            client_msg_id: Uuid::new_v4(),
            created_at: now,
            edited_at: None,
            reactions: Vec::new(),
            mentions: Vec::new(),
            reply_count: 0,
            rank: None,
            pinned: false,
            saved: false,
        };
        let mk_draft = |ch: Uuid, text: &str| LocalDraftRecord {
            channel_id: ch,
            owner_user_id: None,
            text: text.into(),
            mentions: Vec::new(),
            updated_at: now,
        };
        let mk_outbox = |ch: Uuid, text: &str| OutboxEntry {
            client_msg_id: Uuid::new_v4(),
            user_id: Some(Uuid::new_v4()),
            channel_id: ch,
            parent_id: None,
            text: text.into(),
            attachments: Vec::new(),
            mention_user_ids: Vec::new(),
            reply_to_message_id: None,
            created_at: now,
            attempts: 1,
        };

        let keep_dto = mk_ch(ws1, ch_keep, "general");
        let revoked_dto = mk_ch(ws1, ch_revoked, "secret-room");
        let other_ws_dto = mk_ch(ws2, ch_other_ws, "other-ws");
        store
            .upsert_channels(&[keep_dto.clone(), revoked_dto, other_ws_dto])
            .unwrap();

        let revoked_root = mk_msg(ch_revoked, None, 1, "topsecret_alpha_payload");
        let revoked_reply = mk_msg(
            ch_revoked,
            Some(revoked_root.id),
            2,
            "topsecret_reply_payload",
        );
        let keep_msg = mk_msg(ch_keep, None, 1, "retained_general_payload");
        let other_msg = mk_msg(ch_other_ws, None, 1, "retained_other_ws_payload");
        store
            .upsert_messages(&[revoked_root, revoked_reply, keep_msg, other_msg])
            .unwrap();
        store
            .save_draft(&mk_draft(ch_revoked, "secret draft"))
            .unwrap();
        store.save_draft(&mk_draft(ch_keep, "keep draft")).unwrap();
        store
            .enqueue_outbox(&mk_outbox(ch_revoked, "secret outbox"))
            .unwrap();
        store
            .enqueue_outbox(&mk_outbox(ch_keep, "keep outbox"))
            .unwrap();

        // Sync ws1 with only ch_keep: ch_revoked and ALL its data must be atomically purged.
        let removed = store
            .sync_workspace_channels(ws1, std::slice::from_ref(&keep_dto))
            .unwrap();
        assert_eq!(removed, vec![ch_revoked]);
        assert_eq!(
            store
                .list_channels(ws1)
                .unwrap()
                .into_iter()
                .map(|c| c.id)
                .collect::<Vec<_>>(),
            vec![ch_keep]
        );
        assert!(
            store
                .list_channel_messages(ch_revoked, 50)
                .unwrap()
                .is_empty()
        );
        assert!(
            store
                .search_local_messages(None, "topsecret_alpha_payload", 10)
                .unwrap()
                .is_empty()
        );
        assert!(
            store
                .search_local_messages(None, "topsecret_reply_payload", 10)
                .unwrap()
                .is_empty()
        );
        assert_eq!(store.load_draft(ch_revoked).unwrap(), None);
        assert!(
            store
                .list_outbox_for_channel(ch_revoked)
                .unwrap()
                .is_empty()
        );

        // Retained channel and other workspace stay intact.
        assert_eq!(store.list_channel_messages(ch_keep, 50).unwrap().len(), 1);
        assert_eq!(
            store
                .search_local_messages(None, "retained_general_payload", 10)
                .unwrap()
                .len(),
            1
        );
        assert!(store.load_draft(ch_keep).unwrap().is_some());
        assert_eq!(store.list_outbox_for_channel(ch_keep).unwrap().len(), 1);
        assert_eq!(store.list_channels(ws2).unwrap().len(), 1);

        // Explicit purge_channel removes ch_keep and all its cached artifacts.
        store.purge_channel(ch_keep).unwrap();
        assert!(store.list_channels(ws1).unwrap().is_empty());
        assert!(store.list_channel_messages(ch_keep, 50).unwrap().is_empty());
        assert!(
            store
                .search_local_messages(None, "retained_general_payload", 10)
                .unwrap()
                .is_empty()
        );
        assert_eq!(store.load_draft(ch_keep).unwrap(), None);
        assert!(store.list_outbox_for_channel(ch_keep).unwrap().is_empty());

        // Syncing ws2 with an empty slice clears ws2 completely.
        let removed_ws2 = store.sync_workspace_channels(ws2, &[]).unwrap();
        assert_eq!(removed_ws2, vec![ch_other_ws]);
        assert!(store.list_channels(ws2).unwrap().is_empty());
        assert!(
            store
                .search_local_messages(None, "retained_other_ws_payload", 10)
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn sqlite_reset_for_owner_rolls_back_atomically_on_delete_failure() {
        let store = SqliteLocalStore::open_in_memory().expect("in-memory sqlite");
        let ch = Uuid::new_v4();
        let owner_a = Uuid::new_v4().to_string();
        let owner_b = Uuid::new_v4().to_string();

        store.set_preference("owner_key", &owner_a).unwrap();
        store
            .save_draft(&LocalDraftRecord {
                channel_id: ch,
                owner_user_id: None,
                text: "A-only".into(),
                mentions: Vec::new(),
                updated_at: Utc::now(),
            })
            .unwrap();

        // Inject a real SQLite failure during DELETE FROM drafts inside reset_for_owner.
        {
            let conn = store.lock().unwrap();
            conn.execute_batch(
                "CREATE TRIGGER fail_drafts_delete BEFORE DELETE ON drafts BEGIN SELECT RAISE(ABORT, 'injected_clear_failure'); END;",
            )
            .unwrap();
        }

        let err = store
            .reset_for_owner("owner_key", &owner_b, "adopted_key")
            .unwrap_err();
        assert!(err.to_string().contains("injected_clear_failure"));

        // Transaction rolled back: owner preference must NOT have switched to B.
        assert_eq!(
            store.get_preference("owner_key").unwrap().as_deref(),
            Some(owner_a.as_str())
        );
        assert_eq!(store.get_preference("adopted_key").unwrap(), None);

        // Once the fault clears, reset_for_owner wipes A's data and switches owner atomically.
        {
            let conn = store.lock().unwrap();
            conn.execute_batch("DROP TRIGGER fail_drafts_delete;")
                .unwrap();
        }
        store
            .reset_for_owner("owner_key", &owner_b, "adopted_key")
            .unwrap();
        assert_eq!(
            store.get_preference("owner_key").unwrap().as_deref(),
            Some(owner_b.as_str())
        );
        assert_eq!(
            store.get_preference("adopted_key").unwrap().as_deref(),
            Some("1")
        );
        assert_eq!(store.load_draft(ch).unwrap(), None);
    }

    #[test]
    fn sqlite_clear_message_cache_clears_messages_and_fts_while_preserving_drafts_outbox_channels_and_prefs()
     {
        let store = SqliteLocalStore::open_in_memory().expect("in-memory sqlite");
        let ws = Uuid::new_v4();
        let ch = Uuid::new_v4();
        let now = Utc::now();
        store
            .upsert_channels(&[ChannelDto {
                id: ch,
                workspace_id: ws,
                name: "general".into(),
                topic: String::new(),
                kind: "public".into(),
                created_by: None,
                can_manage: false,
                is_default: false,
                last_seq: 1,
                last_read_seq: 0,
                unread_count: 0,
                unread_mention_count: 0,
                pinned_count: 0,
                last_message_at: None,
                last_message_preview: None,
                participants: Vec::new(),
                cleared_before_seq: 0,
                is_group_dm: false,
            }])
            .unwrap();
        store
            .upsert_messages(&[MessageDto {
                id: Uuid::new_v4(),
                channel_id: ch,
                parent_id: None,
                sender_id: Uuid::new_v4(),
                sender_name: "Lin".into(),
                webhook: false,
                seq: 1,
                body: serde_json::json!({ "text": "searchable cached payload" }),
                client_msg_id: Uuid::new_v4(),
                created_at: now,
                edited_at: None,
                reactions: Vec::new(),
                mentions: Vec::new(),
                reply_count: 0,
                rank: None,
                pinned: false,
                saved: false,
            }])
            .unwrap();
        store
            .save_draft(&LocalDraftRecord {
                channel_id: ch,
                owner_user_id: None,
                text: "unsent draft must survive".into(),
                mentions: Vec::new(),
                updated_at: now,
            })
            .unwrap();
        let ob_id = Uuid::new_v4();
        store
            .enqueue_outbox(&OutboxEntry {
                client_msg_id: ob_id,
                user_id: Some(Uuid::new_v4()),
                channel_id: ch,
                parent_id: None,
                text: "pending outbox message".into(),
                attachments: Vec::new(),
                mention_user_ids: Vec::new(),
                reply_to_message_id: None,
                created_at: now,
                attempts: 0,
            })
            .unwrap();
        store.set_preference("oarchat.pref.locale", "en").unwrap();

        assert_eq!(store.list_channel_messages(ch, 10).unwrap().len(), 1);
        assert_eq!(
            store
                .search_local_messages(None, "searchable", 10)
                .unwrap()
                .len(),
            1
        );

        store.clear_message_cache().unwrap();

        assert!(
            store.list_channel_messages(ch, 10).unwrap().is_empty(),
            "clear_message_cache must remove cached messages"
        );
        assert!(
            store
                .search_local_messages(None, "searchable", 10)
                .unwrap()
                .is_empty(),
            "clear_message_cache must clear FTS index"
        );
        assert_eq!(
            store.list_channels(ws).unwrap().len(),
            1,
            "clear_message_cache must preserve channels"
        );
        assert_eq!(
            store.load_draft(ch).unwrap().map(|d| d.text),
            Some("unsent draft must survive".into()),
            "clear_message_cache must preserve local drafts"
        );
        assert_eq!(
            store.list_outbox().unwrap().len(),
            1,
            "clear_message_cache must preserve offline outbox"
        );
        assert_eq!(
            store
                .get_preference("oarchat.pref.locale")
                .unwrap()
                .as_deref(),
            Some("en"),
            "clear_message_cache must preserve preferences"
        );
    }

    #[test]
    fn sqlite_list_channels_preserves_server_sort_index_instead_of_alphabetical_and_keeps_order_on_single_upsert()
     {
        let store = SqliteLocalStore::open_in_memory().unwrap();
        let ws = Uuid::new_v4();
        let mk_ch = |name: &str| ChannelDto {
            id: Uuid::new_v4(),
            workspace_id: ws,
            name: name.into(),
            topic: String::new(),
            kind: "public".into(),
            created_by: None,
            can_manage: true,
            is_default: name == "前端开发",
            last_seq: 1,
            last_read_seq: 1,
            unread_count: 0,
            unread_mention_count: 0,
            pinned_count: 0,
            last_message_at: None,
            last_message_preview: None,
            participants: Vec::new(),
            cleared_before_seq: 0,
            is_group_dm: false,
        };
        let c1 = mk_ch("前端开发");
        let c2 = mk_ch("增长与运营");
        let mut c3 = mk_ch("asdasd");
        store
            .sync_workspace_channels(ws, &[c1.clone(), c2.clone(), c3.clone()])
            .unwrap();
        let listed: Vec<String> = store
            .list_channels(ws)
            .unwrap()
            .into_iter()
            .map(|c| c.name)
            .collect();
        assert_eq!(
            listed,
            vec!["前端开发", "增长与运营", "asdasd"],
            "list_channels must preserve exact server sort_index instead of alphabetical name order"
        );

        // Single-channel live update (e.g., unread count bump) must keep its existing sort_index!
        c3.unread_count = 4;
        store.upsert_channels(std::slice::from_ref(&c3)).unwrap();
        let listed_after: Vec<String> = store
            .list_channels(ws)
            .unwrap()
            .into_iter()
            .map(|c| c.name)
            .collect();
        assert_eq!(
            listed_after,
            vec!["前端开发", "增长与运营", "asdasd"],
            "single-channel upsert must NOT jump updated channel to sort_index 0"
        );
    }

    #[test]
    fn sqlite_clear_channel_messages_up_to_prunes_messages_and_fts_while_preserving_newer_and_other_channels()
     {
        let store = SqliteLocalStore::open_in_memory().expect("in-memory sqlite");
        let (ch_dm, ch_other) = (Uuid::new_v4(), Uuid::new_v4());
        let now = Utc::now();
        let mk_msg = |ch: Uuid, seq: i64, text: &str| MessageDto {
            id: Uuid::new_v4(),
            channel_id: ch,
            parent_id: None,
            sender_id: Uuid::new_v4(),
            sender_name: "Alice".into(),
            webhook: false,
            seq,
            body: serde_json::json!({ "text": text }),
            client_msg_id: Uuid::new_v4(),
            created_at: now,
            edited_at: None,
            reactions: Vec::new(),
            mentions: Vec::new(),
            reply_count: 0,
            rank: None,
            pinned: false,
            saved: false,
        };
        store
            .upsert_messages(&[
                mk_msg(ch_dm, 1, "old_secret_one"),
                mk_msg(ch_dm, 2, "old_secret_two"),
                mk_msg(ch_dm, 3, "fresh_message_three"),
                mk_msg(ch_other, 1, "other_channel_one"),
            ])
            .unwrap();
        store
            .save_draft(&LocalDraftRecord {
                channel_id: ch_dm,
                owner_user_id: None,
                text: "keep my draft".into(),
                mentions: Vec::new(),
                updated_at: now,
            })
            .unwrap();

        store.clear_channel_messages_up_to(ch_dm, 2).unwrap();

        let dm_msgs = store.list_channel_messages(ch_dm, 10).unwrap();
        assert_eq!(dm_msgs.len(), 1);
        assert_eq!(dm_msgs[0].seq, 3);
        assert!(
            store
                .search_local_messages(None, "old_secret_one", 10)
                .unwrap()
                .is_empty()
        );
        assert!(
            store
                .search_local_messages(None, "old_secret_two", 10)
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            store
                .search_local_messages(None, "fresh_message_three", 10)
                .unwrap()
                .len(),
            1
        );
        assert_eq!(store.list_channel_messages(ch_other, 10).unwrap().len(), 1);
        assert_eq!(
            store.load_draft(ch_dm).unwrap().map(|d| d.text),
            Some("keep my draft".into())
        );
    }

    #[test]
    fn prune_channel_messages_also_prunes_child_thread_replies_and_fts() {
        let store = SqliteLocalStore::open_in_memory().unwrap();
        let ch = Uuid::new_v4();
        let now = chrono::Utc::now();
        let root_old = Uuid::new_v4();
        let root_new = Uuid::new_v4();
        let reply_old = Uuid::new_v4();
        let reply_new = Uuid::new_v4();
        let mk = |id: Uuid, parent_id: Option<Uuid>, seq: i64, text: &str| MessageDto {
            id,
            channel_id: ch,
            parent_id,
            sender_id: Uuid::new_v4(),
            sender_name: "Alice".into(),
            webhook: false,
            seq,
            body: serde_json::json!({ "text": text }),
            client_msg_id: Uuid::new_v4(),
            created_at: now,
            edited_at: None,
            reactions: Vec::new(),
            mentions: Vec::new(),
            reply_count: 0,
            rank: None,
            pinned: false,
            saved: false,
        };
        store
            .upsert_messages(&[
                mk(root_old, None, 1, "old_root_alpha"),
                mk(reply_old, Some(root_old), 2, "old_reply_beta"),
                mk(root_new, None, 3, "new_root_gamma"),
                mk(reply_new, Some(root_new), 4, "new_reply_delta"),
            ])
            .unwrap();

        let pruned = store.prune_channel_messages(ch, 1).unwrap();
        assert_eq!(pruned, 2, "must prune evicted root AND its child reply");
        assert!(
            store
                .search_local_messages(None, "old_root_alpha", 10)
                .unwrap()
                .is_empty()
        );
        assert!(
            store
                .search_local_messages(None, "old_reply_beta", 10)
                .unwrap()
                .is_empty(),
            "pruned root's child reply must be removed from messages_fts"
        );
        assert_eq!(
            store
                .search_local_messages(None, "new_reply_delta", 10)
                .unwrap()
                .len(),
            1
        );
    }

    #[test]
    fn sqlite_checkpoint_wal_and_list_thread_replies_survive_reopen() {
        let dir = std::env::temp_dir().join(format!("oarchat-sqlite-wal-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let db_path = dir.join("oarchat_nsh.sqlite");
        let ch = Uuid::new_v4();
        let root_id = Uuid::new_v4();
        let r1 = Uuid::new_v4();
        let r2 = Uuid::new_v4();
        let now = Utc::now();
        let mk = |id: Uuid, parent_id: Option<Uuid>, seq: i64, text: &str| MessageDto {
            id,
            channel_id: ch,
            parent_id,
            sender_id: Uuid::new_v4(),
            sender_name: "Alice".into(),
            webhook: false,
            seq,
            body: serde_json::json!({ "text": text }),
            client_msg_id: Uuid::new_v4(),
            created_at: now,
            edited_at: None,
            reactions: Vec::new(),
            mentions: Vec::new(),
            reply_count: 0,
            rank: None,
            pinned: false,
            saved: false,
        };
        {
            let store = SqliteLocalStore::open(&db_path).expect("open file sqlite");
            store
                .upsert_messages(&[
                    mk(root_id, None, 10, "root message"),
                    mk(r2, Some(root_id), 12, "second reply"),
                    mk(r1, Some(root_id), 11, "first reply"),
                ])
                .unwrap();
            store
                .set_preference("oarchat.members.test", "[1,2]")
                .unwrap();
            store.checkpoint_wal(false).expect("passive WAL checkpoint");
            store.checkpoint_wal(true).expect("truncate WAL checkpoint");
        }
        // Reopen DB (simulating post-update app relaunch) and verify zero data loss.
        let reopened = SqliteLocalStore::open(&db_path).expect("reopen sqlite after restart");
        let roots = reopened.list_channel_messages(ch, 20).unwrap();
        assert_eq!(roots.len(), 1);
        assert_eq!(roots[0].id, root_id);
        let replies = reopened.list_thread_replies(root_id, 20).unwrap();
        assert_eq!(replies.len(), 2);
        assert_eq!(
            replies[0].id, r1,
            "thread replies must be sorted ascending by seq"
        );
        assert_eq!(replies[1].id, r2);
        assert_eq!(
            reopened.get_preference("oarchat.members.test").unwrap(),
            Some("[1,2]".into())
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn sqlite_v5_to_v6_migration_rolls_back_atomically_on_error_and_succeeds_after_clear() {
        let dir = std::env::temp_dir().join(format!("oarchat-sqlite-mig-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let db_path = dir.join("legacy_v5.sqlite");
        let ch = Uuid::new_v4();
        let msg_id = Uuid::new_v4();
        let now = Utc::now();
        let msg = MessageDto {
            id: msg_id,
            channel_id: ch,
            parent_id: None,
            sender_id: Uuid::new_v4(),
            sender_name: "Alice".into(),
            webhook: false,
            seq: 7,
            body: serde_json::json!({"text": "migrated_fts_needle"}),
            client_msg_id: Uuid::new_v4(),
            created_at: now,
            edited_at: None,
            reactions: Vec::new(),
            mentions: Vec::new(),
            reply_count: 0,
            rank: None,
            pinned: false,
            saved: false,
        };
        let payload_json = serde_json::to_string(&msg).unwrap();

        // Build a v5 schema DB with old 2-column `messages_fts(message_id, body_text)`,
        // legacy `channels` (no `sort_index`), legacy `outbox` (no `channel_id`), AND
        // a conflicting table named `idx_messages_parent_id` that triggers failure AFTER
        // `S_UPG_FTS` has already executed inside the migration.
        {
            let conn = Connection::open(&db_path).unwrap();
            conn.execute_batch(
                "CREATE TABLE channels(id TEXT PRIMARY KEY,workspace_id TEXT NOT NULL,name TEXT NOT NULL,payload_json TEXT NOT NULL);
                 CREATE TABLE messages(id TEXT PRIMARY KEY,channel_id TEXT NOT NULL,parent_id TEXT,seq INTEGER NOT NULL,body_text TEXT NOT NULL,payload_json TEXT NOT NULL);
                 CREATE VIRTUAL TABLE messages_fts USING fts5(message_id, body_text);
                 CREATE TABLE outbox(client_msg_id TEXT PRIMARY KEY,created_at TEXT NOT NULL,payload_json TEXT NOT NULL);
                 CREATE TABLE drafts(channel_id TEXT PRIMARY KEY,payload_json TEXT NOT NULL);
                 CREATE TABLE preferences(key TEXT PRIMARY KEY,value TEXT NOT NULL);
                 CREATE TABLE idx_messages_parent_id(blocker INTEGER);
                 PRAGMA user_version = 5;",
            )
            .unwrap();
            conn.execute(
                "INSERT INTO messages(id,channel_id,parent_id,seq,body_text,payload_json) VALUES(?1,?2,NULL,7,'migrated_fts_needle',?3)",
                params![msg_id.to_string(), ch.to_string(), &payload_json],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO messages_fts(message_id,body_text) VALUES(?1,'migrated_fts_needle')",
                params![msg_id.to_string()],
            )
            .unwrap();
        }

        // Open must fail AND roll back the entire v5 -> v6 migration atomically.
        let err = SqliteLocalStore::open(&db_path)
            .err()
            .expect("conflicting table must fail migration");
        assert!(
            err.to_string().contains("idx_messages_parent_id"),
            "unexpected error: {err}"
        );
        {
            let conn = Connection::open(&db_path).unwrap();
            let ver: i64 = conn
                .query_row("PRAGMA user_version", [], |r| r.get(0))
                .unwrap();
            assert_eq!(ver, 5, "failed migration must roll back user_version to 5");
            assert!(
                has_col(&conn, "messages_fts", "message_id").unwrap(),
                "failed migration must roll back DROP/CREATE of messages_fts"
            );
            assert!(
                !has_col(&conn, "channels", "sort_index").unwrap(),
                "failed migration must roll back ALTER TABLE channels"
            );
            assert!(
                !has_col(&conn, "outbox", "channel_id").unwrap(),
                "failed migration must roll back ALTER TABLE outbox"
            );
            // Remove the injected blocker and retry cleanly.
            conn.execute_batch("DROP TABLE idx_messages_parent_id;")
                .unwrap();
        }

        let store = SqliteLocalStore::open(&db_path).expect("retry v5->v8 migration");
        {
            let conn = store.lock().unwrap();
            let ver: i64 = conn
                .query_row("PRAGMA user_version", [], |r| r.get(0))
                .unwrap();
            assert_eq!(ver, 8);
            assert!(!has_col(&conn, "messages_fts", "message_id").unwrap());
            assert!(has_col(&conn, "notebook_notes_cache", "payload_json").unwrap());
            assert!(has_col(&conn, "notebook_folders_cache", "sort_order").unwrap());
            assert!(has_col(&conn, "issues_cache", "payload_json").unwrap());
            assert!(has_col(&conn, "issues_fts", "search_text").unwrap());
        }
        let hits = store
            .search_local_messages(None, "migrated_fts_needle", 10)
            .unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].id, msg_id);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn sqlite_prune_usize_max_guard_cross_channel_search_order_and_parent_tombstone_error() {
        let store = SqliteLocalStore::open_in_memory().unwrap();
        let (ch_old_busy, ch_recent_dm, ch_tie) = (Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4());
        let t_old = chrono::DateTime::parse_from_rfc3339("2025-01-01T00:00:00Z")
            .unwrap()
            .with_timezone(&Utc);
        let t_recent_whole = chrono::DateTime::parse_from_rfc3339("2026-12-23T12:00:00Z")
            .unwrap()
            .with_timezone(&Utc);
        let t_recent_subsec = chrono::DateTime::parse_from_rfc3339("2026-12-23T12:00:00.250Z")
            .unwrap()
            .with_timezone(&Utc);

        let mk = |ch: Uuid,
                  parent: Option<Uuid>,
                  seq: i64,
                  created_at: chrono::DateTime<Utc>,
                  text: &str| MessageDto {
            id: Uuid::new_v4(),
            channel_id: ch,
            parent_id: parent,
            sender_id: Uuid::new_v4(),
            sender_name: "Alice".into(),
            webhook: false,
            seq,
            body: serde_json::json!({"text": text}),
            client_msg_id: Uuid::new_v4(),
            created_at,
            edited_at: None,
            reactions: Vec::new(),
            mentions: Vec::new(),
            reply_count: 0,
            rank: None,
            pinned: false,
            saved: false,
        };

        let old_high_seq = mk(ch_old_busy, None, 50_000, t_old, "deploy_order_needle old");
        let recent_dm_whole = mk(
            ch_recent_dm,
            None,
            1,
            t_recent_whole,
            "deploy_order_needle dm_whole",
        );
        let recent_tie_low = mk(
            ch_recent_dm,
            None,
            2,
            t_recent_subsec,
            "deploy_order_needle tie_low",
        );
        let recent_tie_high = mk(
            ch_tie,
            None,
            10,
            t_recent_subsec,
            "deploy_order_needle tie_high",
        );
        store
            .upsert_messages(&[
                old_high_seq.clone(),
                recent_dm_whole.clone(),
                recent_tie_low.clone(),
                recent_tie_high.clone(),
            ])
            .unwrap();

        // 21(b): `usize::MAX` keep/lim must saturate to `i64::MAX` (never negative OFFSET/LIMIT).
        assert_eq!(
            store
                .prune_channel_messages(ch_recent_dm, usize::MAX)
                .unwrap(),
            0
        );
        assert_eq!(
            store
                .list_channel_messages(ch_recent_dm, usize::MAX)
                .unwrap()
                .len(),
            2
        );
        assert_eq!(
            store
                .search_local_messages(None, "deploy_order_needle", usize::MAX)
                .unwrap()
                .len(),
            4
        );

        // 21(d): Cross-channel search orders by `created_at DESC, seq DESC` (subsec > whole > old high seq).
        let hits = store
            .search_local_messages(None, "deploy_order_needle", 10)
            .unwrap();
        let hit_ids: Vec<Uuid> = hits.into_iter().map(|m| m.id).collect();
        assert_eq!(
            hit_ids,
            vec![
                recent_tie_high.id,
                recent_tie_low.id,
                recent_dm_whole.id,
                old_high_seq.id
            ],
            "recent DM must rank above old high-volume channel, with seq DESC tie-breaker"
        );

        // 21(c): `upsert_messages` must propagate `parent_id` tombstone query errors instead of swallowing them.
        let parent_id = Uuid::new_v4();
        let reply = mk(ch_recent_dm, Some(parent_id), 99, t_recent_subsec, "reply");
        {
            let conn = store.lock().unwrap();
            conn.execute_batch(&format!(
                "DROP TABLE deleted_message_tombstones;
                 CREATE TABLE tomb_backing(message_id TEXT PRIMARY KEY);
                 INSERT INTO tomb_backing(message_id) VALUES('{parent_id}');
                 CREATE VIEW deleted_message_tombstones AS
                   SELECT message_id FROM tomb_backing
                   WHERE CASE WHEN message_id = '{parent_id}' THEN json('not-valid-json') ELSE 1 END;"
            ))
            .unwrap();
        }
        let err = store
            .upsert_messages(std::slice::from_ref(&reply))
            .expect_err("parent tombstone SQLite error must propagate");
        assert!(
            err.to_string().contains("malformed JSON"),
            "expected propagated JSON error, got {err}"
        );
        assert!(
            store.list_thread_replies(parent_id, 10).unwrap().is_empty(),
            "failed upsert must roll back and not insert reply"
        );
    }

    #[test]
    fn sqlite_search_returns_recent_messages_first_after_large_older_history_backfill() {
        let store = SqliteLocalStore::open_in_memory().unwrap();
        let ch = Uuid::new_v4();
        let today = chrono::DateTime::parse_from_rfc3339("2026-12-23T12:00:00Z")
            .unwrap()
            .with_timezone(&Utc);
        let old_base = chrono::DateTime::parse_from_rfc3339("2024-01-01T00:00:00Z")
            .unwrap()
            .with_timezone(&Utc);

        let mk = |seq: i64, created_at: chrono::DateTime<Utc>, text: &str| MessageDto {
            id: Uuid::new_v4(),
            channel_id: ch,
            parent_id: None,
            sender_id: Uuid::new_v4(),
            sender_name: "Alice".into(),
            webhook: false,
            seq,
            body: serde_json::json!({"text": text}),
            client_msg_id: Uuid::new_v4(),
            created_at,
            edited_at: None,
            reactions: Vec::new(),
            mentions: Vec::new(),
            reply_count: 0,
            rank: None,
            pinned: false,
            saved: false,
        };

        // Insert today's messages first so they receive the smallest SQLite rowids (1, 2).
        let today_older = mk(
            10_001,
            today - chrono::Duration::seconds(10),
            "backfill_needle today_older",
        );
        let today_newest = mk(10_002, today, "backfill_needle today_newest");
        store
            .upsert_messages(&[today_older.clone(), today_newest.clone()])
            .unwrap();

        // Backfill 250 older messages matching the same keyword AFTER today's messages,
        // giving the older history strictly larger SQLite rowids (3..=252).
        let backfill: Vec<MessageDto> = (1..=250i64)
            .map(|i| {
                mk(
                    i,
                    old_base + chrono::Duration::seconds(i),
                    &format!("backfill_needle legacy_{i}"),
                )
            })
            .collect();
        store.upsert_messages(&backfill).unwrap();

        let hits = store
            .search_local_messages(None, "backfill_needle", 5)
            .unwrap();
        assert_eq!(hits.len(), 5);
        assert_eq!(
            hits[0].id, today_newest.id,
            "newest today message must rank first despite having the smallest SQLite rowid"
        );
        assert_eq!(
            hits[1].id, today_older.id,
            "second today message must rank second despite large older history backfill"
        );
    }

    #[test]
    fn sqlite_clear_all_and_reset_for_owner_scrub_free_pages_and_wal_bytes() {
        let dir = std::env::temp_dir().join(format!("oarchat_sqlite_scrub_{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let db_path = dir.join("cache.sqlite");
        let wal_path = dir.join("cache.sqlite-wal");

        let secret = "ULTRA_SECRET_MESSAGE_PAYLOAD_9876543210_CLEAR_TEST";
        let store = SqliteLocalStore::open(&db_path).expect("open file sqlite");
        let ch = Uuid::new_v4();
        let now = Utc::now();
        let msg = MessageDto {
            id: Uuid::new_v4(),
            channel_id: ch,
            parent_id: None,
            sender_id: Uuid::new_v4(),
            sender_name: "Alice".into(),
            webhook: false,
            seq: 1,
            body: serde_json::json!({"text": secret}),
            client_msg_id: Uuid::new_v4(),
            created_at: now,
            edited_at: None,
            reactions: Vec::new(),
            mentions: Vec::new(),
            reply_count: 0,
            rank: None,
            pinned: false,
            saved: false,
        };
        store.upsert_messages(&[msg]).unwrap();
        store.set_preference("oarchat.files.ws1", secret).unwrap();

        store.clear_all().unwrap();

        let contains_needle = |path: &Path, needle: &[u8]| -> bool {
            std::fs::read(path)
                .map(|bytes| bytes.windows(needle.len()).any(|w| w == needle))
                .unwrap_or(false)
        };
        assert!(
            !contains_needle(&db_path, secret.as_bytes()),
            "clear_all must scrub deleted data from SQLite pages via secure_delete + VACUUM"
        );
        assert!(
            !contains_needle(&wal_path, secret.as_bytes()),
            "clear_all must truncate WAL frames so deleted data cannot be recovered"
        );

        let secret2 = "SECOND_SECRET_FOR_OWNER_RESET_1234567890";
        store
            .set_preference("oarchat.threads.ws1", secret2)
            .unwrap();
        store
            .reset_for_owner(
                "oarchat.cache_owner",
                &Uuid::new_v4().to_string(),
                "oarchat.adopted",
            )
            .unwrap();
        assert!(!contains_needle(&db_path, secret2.as_bytes()));
        assert!(!contains_needle(&wal_path, secret2.as_bytes()));

        drop(store);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn sqlite_has_any_user_data_counts_non_migration_preferences() {
        let store = SqliteLocalStore::open_in_memory().expect("in-memory sqlite");
        assert!(!store.has_any_user_data().unwrap());

        // Legacy migration marker alone is not user data.
        store
            .set_preference(crate::LEGACY_MIGRATION_PREF_KEY, "1")
            .unwrap();
        assert!(!store.has_any_user_data().unwrap());

        // Internal keychain unsynced marker (both "1" and cleared "") is not user data.
        store
            .set_preference(crate::KEYCHAIN_UNSYNCED_REFRESH_PREF_KEY, "1")
            .unwrap();
        assert!(!store.has_any_user_data().unwrap());
        store
            .set_preference(crate::KEYCHAIN_UNSYNCED_REFRESH_PREF_KEY, "")
            .unwrap();
        assert!(!store.has_any_user_data().unwrap());

        // Empty-value preference is not user data.
        store.set_preference("oarchat.empty_pref", "").unwrap();
        assert!(!store.has_any_user_data().unwrap());

        // Any other non-empty preference (e.g., cached link previews or workspace summaries) IS user data.
        store
            .set_preference("oarchat.files.00000000-0000-0000-0000-000000000001", "[{}]")
            .unwrap();
        assert!(store.has_any_user_data().unwrap());

        store.clear_all().unwrap();
        assert!(!store.has_any_user_data().unwrap());
    }

    #[test]
    fn fts5_rebuild_physically_purges_deleted_message_terms_from_db_file() {
        let dir = std::env::temp_dir().join(format!("oarchat-fts-purge-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let db_path = dir.join("cache.db");
        let wal_path = dir.join("cache.db-wal");
        let store = SqliteLocalStore::open(&db_path).expect("open sqlite");

        let ch_id = Uuid::new_v4();
        let sender_id = Uuid::new_v4();
        let secret_a = "FTS_PURGE_SECRET_NEEDLE_ALPHA_918273645";
        let secret_b = "FTS_PURGE_SECRET_NEEDLE_BETA_564738291";
        let msg_a_id = Uuid::new_v4();
        let msg_b_id = Uuid::new_v4();
        let mk_msg = |id: Uuid, seq: i64, text: &str| MessageDto {
            id,
            channel_id: ch_id,
            parent_id: None,
            sender_id,
            sender_name: "Alice".into(),
            webhook: false,
            seq,
            body: serde_json::json!({ "text": text }),
            client_msg_id: Uuid::new_v4(),
            created_at: chrono::Utc::now(),
            edited_at: None,
            reactions: Vec::new(),
            mentions: Vec::new(),
            reply_count: 0,
            rank: None,
            pinned: false,
            saved: false,
        };
        store
            .upsert_messages(&[mk_msg(msg_a_id, 1, secret_a), mk_msg(msg_b_id, 2, secret_b)])
            .unwrap();
        store.checkpoint_wal(true).unwrap();

        let contains_needle = |path: &Path, needle: &[u8]| -> bool {
            std::fs::read(path)
                .map(|bytes| bytes.windows(needle.len()).any(|w| w == needle))
                .unwrap_or(false)
        };
        assert!(contains_needle(&db_path, secret_a.as_bytes()));

        // Deleting a single message must rebuild FTS5 so its inverted-index terms are scrubbed.
        store.delete_message(msg_a_id).unwrap();
        store.checkpoint_wal(true).unwrap();
        assert!(
            !contains_needle(&db_path, secret_a.as_bytes()),
            "deleted message FTS5 terms must not linger in SQLite DB pages"
        );
        assert!(
            !contains_needle(&wal_path, secret_a.as_bytes()),
            "deleted message FTS5 terms must not linger in WAL after TRUNCATE checkpoint"
        );
        assert_eq!(
            store
                .search_local_messages(None, secret_b, 10)
                .unwrap()
                .len(),
            1
        );

        // Clearing message cache must also rebuild FTS5 + VACUUM so zero FTS terms remain.
        store.clear_message_cache().unwrap();
        assert!(!contains_needle(&db_path, secret_b.as_bytes()));
        assert!(!contains_needle(&wal_path, secret_b.as_bytes()));

        drop(store);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn fts5_optimize_scrubs_empty_table_edits_and_sync_while_throttling_rolling_prunes() {
        let dir = std::env::temp_dir().join(format!("oarchat-fts-opt-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let db_path = dir.join("cache.db");
        let wal_path = dir.join("cache.db-wal");
        let store = SqliteLocalStore::open(&db_path).expect("open sqlite");

        let ws = Uuid::new_v4();
        let (ch1, ch2, ch3) = (Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4());
        let sender_id = Uuid::new_v4();
        let mk_ch = |id: Uuid, name: &str| ChannelDto {
            id,
            workspace_id: ws,
            name: name.into(),
            topic: String::new(),
            kind: "private".into(),
            created_by: None,
            can_manage: false,
            is_default: false,
            last_seq: 1,
            last_read_seq: 1,
            unread_count: 0,
            unread_mention_count: 0,
            pinned_count: 0,
            last_message_at: None,
            last_message_preview: None,
            participants: Vec::new(),
            cleared_before_seq: 0,
            is_group_dm: false,
        };
        let mk_msg = |ch: Uuid, id: Uuid, seq: i64, text: &str| MessageDto {
            id,
            channel_id: ch,
            parent_id: None,
            sender_id,
            sender_name: "Alice".into(),
            webhook: false,
            seq,
            body: serde_json::json!({ "text": text }),
            client_msg_id: Uuid::new_v4(),
            created_at: chrono::Utc::now(),
            edited_at: None,
            reactions: Vec::new(),
            mentions: Vec::new(),
            reply_count: 0,
            rank: None,
            pinned: false,
            saved: false,
        };
        let contains_needle = |path: &Path, needle: &[u8]| -> bool {
            std::fs::read(path)
                .map(|bytes| bytes.windows(needle.len()).any(|w| w == needle))
                .unwrap_or(false)
        };

        // 1. Deleting the sole message leaves an empty FTS5 table and physically scrubs its term.
        let sole_id = Uuid::new_v4();
        let sole_secret = "SOLE_FTS_SECRET_TERM_741852963";
        store
            .upsert_messages(&[mk_msg(ch1, sole_id, 1, sole_secret)])
            .unwrap();
        store.checkpoint_wal(true).unwrap();
        assert!(contains_needle(&db_path, sole_secret.as_bytes()));
        store.delete_message(sole_id).unwrap();
        store.checkpoint_wal(true).unwrap();
        assert!(!contains_needle(&db_path, sole_secret.as_bytes()));
        assert!(!contains_needle(&wal_path, sole_secret.as_bytes()));

        // 2. Editing a message physically scrubs the old term from FTS5 segments.
        let edit_id = Uuid::new_v4();
        let old_secret = "EDITED_OUT_SECRET_TOKEN_963852741";
        store
            .upsert_messages(&[mk_msg(ch1, edit_id, 2, old_secret)])
            .unwrap();
        store.checkpoint_wal(true).unwrap();
        assert!(contains_needle(&db_path, old_secret.as_bytes()));
        store
            .upsert_messages(&[mk_msg(ch1, edit_id, 2, "benign replacement text")])
            .unwrap();
        store.checkpoint_wal(true).unwrap();
        assert!(!contains_needle(&db_path, old_secret.as_bytes()));
        assert!(!contains_needle(&wal_path, old_secret.as_bytes()));

        // 3. Multi-channel removal in sync_workspace_channels compacts FTS5 once and scrubs all removed terms.
        store
            .upsert_channels(&[mk_ch(ch1, "keep"), mk_ch(ch2, "drop1"), mk_ch(ch3, "drop2")])
            .unwrap();
        let drop1_secret = "SYNC_DROP_ONE_SECRET_159357246";
        let drop2_secret = "SYNC_DROP_TWO_SECRET_852456951";
        store
            .upsert_messages(&[
                mk_msg(ch2, Uuid::new_v4(), 1, drop1_secret),
                mk_msg(ch3, Uuid::new_v4(), 1, drop2_secret),
            ])
            .unwrap();
        store.checkpoint_wal(true).unwrap();
        let removed = store
            .sync_workspace_channels(ws, &[mk_ch(ch1, "keep")])
            .unwrap();
        assert_eq!(removed.len(), 2);
        store.checkpoint_wal(true).unwrap();
        assert!(!contains_needle(&db_path, drop1_secret.as_bytes()));
        assert!(!contains_needle(&db_path, drop2_secret.as_bytes()));
        assert!(!contains_needle(&wal_path, drop1_secret.as_bytes()));
        assert!(!contains_needle(&wal_path, drop2_secret.as_bytes()));

        // 4. Rolling 1-row eviction in prune_channel_messages throttles FTS compaction instead of
        //    compacting on every eviction, empty->non-empty upsert does not force compaction, and
        //    checkpoint_wal(true) flushes deferred FTS compaction.
        let pruned_secret = "ROLLING_EVICT_SECRET_357159486";
        let empty_msg_id = Uuid::new_v4();
        store
            .upsert_messages(&[
                mk_msg(ch1, Uuid::new_v4(), 10, pruned_secret),
                mk_msg(ch1, Uuid::new_v4(), 11, "retained recent message"),
                mk_msg(ch1, empty_msg_id, 12, ""),
            ])
            .unwrap();
        let pruned = store.prune_channel_messages(ch1, 2).unwrap();
        assert_eq!(pruned, 2);
        assert!(
            store.pending_fts_evictions.load(Ordering::Relaxed) >= 2,
            "small rolling prune should defer FTS compaction"
        );
        assert!(
            store
                .search_local_messages(None, pruned_secret, 10)
                .unwrap()
                .is_empty()
        );
        // Empty -> non-empty body_text update must not trigger FTS delete/compaction.
        store
            .upsert_messages(&[mk_msg(ch1, empty_msg_id, 12, "now has caption text")])
            .unwrap();
        assert!(
            store.pending_fts_evictions.load(Ordering::Relaxed) >= 2,
            "empty->non-empty upsert must not trigger unnecessary FTS compaction"
        );
        // Truncate WAL checkpoint flushes deferred FTS compaction and physically scrubs pruned terms.
        store.checkpoint_wal(true).unwrap();
        assert_eq!(store.pending_fts_evictions.load(Ordering::Relaxed), 0);
        assert!(!contains_needle(&db_path, pruned_secret.as_bytes()));
        assert!(!contains_needle(&wal_path, pruned_secret.as_bytes()));

        drop(store);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn s4_7_and_s4_2_sqlite_workspace_search_filter_and_vault_rollback_guard() {
        let store = SqliteLocalStore::open_in_memory().unwrap();
        let (ws_a, ws_b) = (Uuid::new_v4(), Uuid::new_v4());
        let (ch_a, ch_b) = (Uuid::new_v4(), Uuid::new_v4());
        let mk_ch = |ws: Uuid, id: Uuid, name: &str| ChannelDto {
            id,
            workspace_id: ws,
            name: name.into(),
            topic: String::new(),
            kind: "public".into(),
            created_by: None,
            can_manage: true,
            is_default: false,
            last_seq: 1,
            last_read_seq: 0,
            unread_count: 0,
            unread_mention_count: 0,
            pinned_count: 0,
            last_message_at: None,
            last_message_preview: None,
            participants: Vec::new(),
            cleared_before_seq: 0,
            is_group_dm: false,
        };
        let mk_msg = |ch: Uuid, id: Uuid, seq: i64, text: &str| MessageDto {
            id,
            channel_id: ch,
            parent_id: None,
            sender_id: Uuid::new_v4(),
            sender_name: "Alice".into(),
            webhook: false,
            seq,
            body: serde_json::json!({"text": text}),
            client_msg_id: Uuid::new_v4(),
            created_at: Utc::now(),
            edited_at: None,
            reactions: Vec::new(),
            mentions: Vec::new(),
            reply_count: 0,
            rank: None,
            pinned: false,
            saved: false,
        };
        store
            .upsert_channels(&[mk_ch(ws_a, ch_a, "alpha"), mk_ch(ws_b, ch_b, "beta")])
            .unwrap();
        let msg_a = mk_msg(ch_a, Uuid::new_v4(), 1, "shared_needle_token in ws A");
        let msg_b = mk_msg(ch_b, Uuid::new_v4(), 2, "shared_needle_token in ws B");
        store
            .upsert_messages(&[msg_a.clone(), msg_b.clone()])
            .unwrap();

        let hits_a = store
            .search_local_messages(Some(ws_a), "shared_needle_token", 10)
            .unwrap();
        assert_eq!(hits_a.len(), 1);
        assert_eq!(hits_a[0].id, msg_a.id);

        let hits_b = store
            .search_local_messages(Some(ws_b), "shared_needle_token", 10)
            .unwrap();
        assert_eq!(hits_b.len(), 1);
        assert_eq!(hits_b[0].id, msg_b.id);

        let hits_all = store
            .search_local_messages(None, "shared_needle_token", 10)
            .unwrap();
        assert_eq!(hits_all.len(), 2);

        // S4-2: Vault rollback guard rejects lower vault_version for same key_fingerprint,
        // while allowing reset when key_fingerprint changes.
        let uid = Uuid::new_v4();
        let mut v3 = NotebookVaultDto {
            user_id: uid,
            kdf_algorithm: "argon2id-v1".into(),
            kdf_salt_b64: "AAAAAAAAAAAAAAAAAAAAAA==".into(),
            kdf_mem_kib: 65_536,
            kdf_iters: 3,
            kdf_parallelism: 1,
            wrapped_master_key_b64: "A".repeat(64),
            wrapped_master_key_nonce_b64: "A".repeat(32),
            recovery_wrapped_master_key_b64: None,
            recovery_wrapped_master_key_nonce_b64: None,
            has_recovery_code: false,
            x25519_public_key_b64: "A".repeat(44),
            wrapped_x25519_private_key_b64: "A".repeat(64),
            wrapped_x25519_private_key_nonce_b64: "A".repeat(32),
            key_fingerprint: "FP-1".into(),
            vault_version: 3,
            updated_at: Utc::now(),
        };
        store.save_notebook_vault(uid, &v3).unwrap();
        let mut v2_rollback = v3.clone();
        v2_rollback.vault_version = 2;
        store.save_notebook_vault(uid, &v2_rollback).unwrap();
        assert_eq!(
            store
                .load_notebook_vault(uid)
                .unwrap()
                .unwrap()
                .vault_version,
            3
        );
        v3.key_fingerprint = "FP-2".into();
        v3.vault_version = 1;
        store.save_notebook_vault(uid, &v3).unwrap();
        let after_reset = store.load_notebook_vault(uid).unwrap().unwrap();
        assert_eq!(after_reset.key_fingerprint, "FP-2");
        assert_eq!(after_reset.vault_version, 1);
    }

    #[test]
    fn issues_cache_and_fts5_search_roundtrip_and_clear() {
        let store = SqliteLocalStore::open_in_memory().unwrap();
        let ws = Uuid::new_v4();
        let now = Utc::now();
        let iss = IssueDto {
            id: Uuid::new_v4(),
            workspace_id: ws,
            number: 142,
            key: "OAR-142".into(),
            title: "Fix SQLite WAL reconnect race".into(),
            description: "Ensure inflight_epoch optimistic lock prevents duplicate send".into(),
            status: "in_progress".into(),
            priority: "urgent".into(),
            assignee_id: None,
            assignee_name: Some("Alex Chen".into()),
            creator_id: None,
            creator_name: "Elena Vance".into(),
            channel_id: None,
            channel_name: Some("engineering".into()),
            project_id: None,
            cycle_id: None,
            cycle_name: Some("Cycle 12".into()),
            labels: vec!["Rust".into(), "Sync".into()],
            source_type: Some("chat".into()),
            source_label: None,
            source_quote: None,
            source_message_id: None,
            source_beacon_node_id: None,
            source_support_session_id: None,
            notebook_note_id: None,
            notebook_title: None,
            git_branch: "fix/oar-142-wal".into(),
            git_branch_custom: false,
            pr_ref: Some("PR #418".into()),
            card_message_id: None,
            snoozed_until: None,
            subtasks: vec![],
            activities: vec![],
            created_at: now,
            updated_at: now,
        };
        store
            .upsert_issues_cache(std::slice::from_ref(&iss))
            .unwrap();
        assert_eq!(store.list_cached_issues(ws).unwrap().len(), 1);
        let hits = store.search_cached_issues(ws, "WAL", 10).unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].key, "OAR-142");
        store.delete_cached_issue(iss.id).unwrap();
        assert!(store.list_cached_issues(ws).unwrap().is_empty());
        assert!(
            store
                .search_cached_issues(ws, "WAL", 10)
                .unwrap()
                .is_empty()
        );
    }
}
