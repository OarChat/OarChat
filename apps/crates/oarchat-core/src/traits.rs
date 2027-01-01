use chrono::{DateTime, Utc};
use oarchat_protocol::{
    AttachmentRequest, ChannelDto, DraftMentionDto, IssueDto, MessageDto, NotebookFolderDto,
    NotebookNoteDto, NotebookVaultDto,
};
use serde::{Deserialize, Serialize};
use thiserror::Error;
use uuid::Uuid;

#[derive(Debug, Error)]
pub enum CoreError {
    #[error("storage error: {0}")]
    Storage(String),
    #[error("transport error: {0}")]
    Transport(String),
    #[error("credential store unavailable (fail-closed): {0}")]
    CredentialsUnavailable(String),
    #[error("protocol error: {0}")]
    Protocol(String),
}
pub type CoreResult<T> = Result<T, CoreError>;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HttpRequest {
    pub method: String,
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub body: Option<Vec<u8>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HttpResponse {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

pub trait Transport {
    fn execute(&self, request: HttpRequest) -> CoreResult<HttpResponse>;
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OutboxEntry {
    pub client_msg_id: Uuid,
    #[serde(default)]
    pub user_id: Option<Uuid>,
    pub channel_id: Uuid,
    pub parent_id: Option<Uuid>,
    pub text: String,
    #[serde(default)]
    pub attachments: Vec<AttachmentRequest>,
    #[serde(default)]
    pub mention_user_ids: Vec<Uuid>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply_to_message_id: Option<Uuid>,
    pub created_at: DateTime<Utc>,
    pub attempts: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocalDraftRecord {
    pub channel_id: Uuid,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner_user_id: Option<Uuid>,
    pub text: String,
    pub mentions: Vec<DraftMentionDto>,
    pub updated_at: DateTime<Utc>,
}

pub trait LocalStore {
    fn upsert_channels(&self, channels: &[ChannelDto]) -> CoreResult<()>;
    fn sync_workspace_channels(
        &self,
        workspace_id: Uuid,
        channels: &[ChannelDto],
    ) -> CoreResult<Vec<Uuid>>;
    fn purge_channel(&self, channel_id: Uuid) -> CoreResult<()>;
    /// Removes only the sidebar channel listing row while preserving cached
    /// messages, drafts, and pending outbox entries (used for reversible DM hide).
    fn remove_channel_listing(&self, _channel_id: Uuid) -> CoreResult<()> {
        Ok(())
    }
    fn clear_channel_messages_up_to(&self, _channel_id: Uuid, _max_seq: i64) -> CoreResult<()> {
        Ok(())
    }
    fn list_channels(&self, workspace_id: Uuid) -> CoreResult<Vec<ChannelDto>>;
    fn upsert_messages(&self, messages: &[MessageDto]) -> CoreResult<()>;
    fn delete_message(&self, _message_id: Uuid) -> CoreResult<()> {
        Ok(())
    }
    fn list_deleted_message_ids(&self) -> CoreResult<Vec<Uuid>> {
        Ok(Vec::new())
    }
    fn is_message_deleted(&self, _message_id: Uuid) -> CoreResult<bool> {
        Ok(false)
    }
    fn has_any_user_data(&self) -> CoreResult<bool> {
        Ok(!self.list_outbox()?.is_empty())
    }
    fn list_channel_messages(&self, channel_id: Uuid, limit: usize) -> CoreResult<Vec<MessageDto>>;
    /// Lists all cached messages in `channel_id`, including thread replies (`parent_id IS NOT NULL`),
    /// without a row limit (used for security scrubs such as Guest downgrade card redaction).
    fn list_all_channel_messages(&self, channel_id: Uuid) -> CoreResult<Vec<MessageDto>> {
        self.list_channel_messages(channel_id, usize::MAX)
    }
    fn list_thread_replies(&self, _parent_id: Uuid, _limit: usize) -> CoreResult<Vec<MessageDto>> {
        Ok(Vec::new())
    }
    fn checkpoint_wal(&self, _truncate: bool) -> CoreResult<()> {
        Ok(())
    }
    fn search_local_messages(
        &self,
        workspace_id: Option<Uuid>,
        query: &str,
        limit: usize,
    ) -> CoreResult<Vec<MessageDto>>;
    fn prune_channel_messages(&self, _ch: Uuid, _keep: usize) -> CoreResult<usize> {
        Ok(0)
    }
    fn enqueue_outbox(&self, entry: &OutboxEntry) -> CoreResult<()>;
    fn enqueue_outbox_batch(&self, es: &[OutboxEntry]) -> CoreResult<()> {
        es.iter().try_for_each(|e| self.enqueue_outbox(e))
    }
    fn list_outbox(&self) -> CoreResult<Vec<OutboxEntry>>;
    fn remove_outbox(&self, client_msg_id: Uuid) -> CoreResult<()>;
    fn count_outbox(&self) -> CoreResult<usize> {
        Ok(self.list_outbox()?.len())
    }
    fn list_outbox_for_channel(&self, ch: Uuid) -> CoreResult<Vec<OutboxEntry>> {
        Ok(self
            .list_outbox()?
            .into_iter()
            .filter(|e| e.channel_id == ch)
            .collect())
    }
    fn adopt_outbox_owner(&self, owner: Uuid) -> CoreResult<usize> {
        let mut n = 0usize;
        for mut e in self.list_outbox()? {
            if e.user_id.is_none() {
                e.user_id = Some(owner);
                self.enqueue_outbox(&e)?;
                n += 1;
            }
        }
        Ok(n)
    }
    fn save_draft(&self, draft: &LocalDraftRecord) -> CoreResult<()>;
    fn load_draft(&self, channel_id: Uuid) -> CoreResult<Option<LocalDraftRecord>>;
    fn delete_draft(&self, channel_id: Uuid) -> CoreResult<()>;
    fn seed_drafts_if_absent(&self, drafts: &[LocalDraftRecord]) -> CoreResult<Vec<Uuid>> {
        let mut out = Vec::new();
        for d in drafts {
            if self.load_draft(d.channel_id)?.is_none() {
                self.save_draft(d)?;
                out.push(d.channel_id);
            }
        }
        Ok(out)
    }
    fn set_preference(&self, key: &str, value: &str) -> CoreResult<()>;
    fn get_preference(&self, key: &str) -> CoreResult<Option<String>>;
    /// Stores the zero-knowledge encrypted `NotebookVaultDto` locally (no
    /// password or plaintext Master Key is ever stored in SQLite).
    fn save_notebook_vault(&self, _user_id: Uuid, _vault: &NotebookVaultDto) -> CoreResult<()> {
        Ok(())
    }
    fn load_notebook_vault(&self, _user_id: Uuid) -> CoreResult<Option<NotebookVaultDto>> {
        Ok(None)
    }
    /// Stores zero-knowledge encrypted `NotebookNoteDto` ciphertext records
    /// locally for instant offline load without writing plaintext to disk.
    fn upsert_notebook_notes(&self, _notes: &[NotebookNoteDto]) -> CoreResult<()> {
        Ok(())
    }
    fn list_notebook_notes(&self, _workspace_id: Uuid) -> CoreResult<Vec<NotebookNoteDto>> {
        Ok(Vec::new())
    }
    fn delete_notebook_note(&self, _note_id: Uuid) -> CoreResult<()> {
        Ok(())
    }
    /// Stores zero-knowledge encrypted `NotebookFolderDto` ciphertext records
    /// locally for instant offline load without writing plaintext folder names.
    fn upsert_notebook_folders(&self, _folders: &[NotebookFolderDto]) -> CoreResult<()> {
        Ok(())
    }
    fn list_notebook_folders(&self, _workspace_id: Uuid) -> CoreResult<Vec<NotebookFolderDto>> {
        Ok(Vec::new())
    }
    fn delete_notebook_folder(&self, _folder_id: Uuid) -> CoreResult<()> {
        Ok(())
    }
    fn purge_workspace_notebook_cache(&self, _workspace_id: Uuid) -> CoreResult<()> {
        Ok(())
    }
    /// Atomically replaces all cached notebook notes & folders for `workspace_id`
    /// in a single transaction so partial writes cannot leave a torn cache on crash.
    fn replace_notebook_workspace_cache(
        &self,
        workspace_id: Uuid,
        notes: &[NotebookNoteDto],
        folders: &[NotebookFolderDto],
    ) -> CoreResult<()> {
        self.purge_workspace_notebook_cache(workspace_id)?;
        if !notes.is_empty() {
            self.upsert_notebook_notes(notes)?;
        }
        if !folders.is_empty() {
            self.upsert_notebook_folders(folders)?;
        }
        Ok(())
    }
    /// Atomically replaces all cached notebook notes for `workspace_id`
    /// in a single transaction.
    fn replace_notebook_notes_cache(
        &self,
        workspace_id: Uuid,
        notes: &[NotebookNoteDto],
    ) -> CoreResult<()> {
        let keep: std::collections::HashSet<Uuid> = notes.iter().map(|n| n.id).collect();
        for old in self.list_notebook_notes(workspace_id)? {
            if !keep.contains(&old.id) {
                self.delete_notebook_note(old.id)?;
            }
        }
        if !notes.is_empty() {
            self.upsert_notebook_notes(notes)?;
        }
        Ok(())
    }
    /// Atomically replaces all cached notebook folders for `workspace_id`
    /// in a single transaction.
    fn replace_notebook_folders_cache(
        &self,
        workspace_id: Uuid,
        folders: &[NotebookFolderDto],
    ) -> CoreResult<()> {
        let keep: std::collections::HashSet<Uuid> = folders.iter().map(|f| f.id).collect();
        for old in self.list_notebook_folders(workspace_id)? {
            if !keep.contains(&old.id) {
                self.delete_notebook_folder(old.id)?;
            }
        }
        if !folders.is_empty() {
            self.upsert_notebook_folders(folders)?;
        }
        Ok(())
    }
    fn clear_notebook_cache(&self) -> CoreResult<()> {
        Ok(())
    }
    /// Local SQLite WAL + FTS5 cache for 0ms offline Issues switching and Cmd+K search.
    fn upsert_issues_cache(&self, _issues: &[IssueDto]) -> CoreResult<()> {
        Ok(())
    }
    fn list_cached_issues(&self, _workspace_id: Uuid) -> CoreResult<Vec<IssueDto>> {
        Ok(Vec::new())
    }
    fn search_cached_issues(
        &self,
        _workspace_id: Uuid,
        _query: &str,
        _limit: usize,
    ) -> CoreResult<Vec<IssueDto>> {
        Ok(Vec::new())
    }
    fn delete_cached_issue(&self, _issue_id: Uuid) -> CoreResult<()> {
        Ok(())
    }
    fn replace_workspace_issues_cache(
        &self,
        workspace_id: Uuid,
        issues: &[IssueDto],
    ) -> CoreResult<()> {
        let keep: std::collections::HashSet<Uuid> = issues.iter().map(|i| i.id).collect();
        for old in self.list_cached_issues(workspace_id)? {
            if !keep.contains(&old.id) {
                self.delete_cached_issue(old.id)?;
            }
        }
        if !issues.is_empty() {
            self.upsert_issues_cache(issues)?;
        }
        Ok(())
    }
    fn clear_issues_cache(&self) -> CoreResult<()> {
        Ok(())
    }
    fn clear_message_cache(&self) -> CoreResult<()>;
    fn clear_all(&self) -> CoreResult<()>;
    fn reset_for_owner(
        &self,
        owner_pref_key: &str,
        owner_value: &str,
        adopted_pref_key: &str,
    ) -> CoreResult<()>;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredCredentials {
    pub refresh_token: String,
    pub api_base_url: String,
    pub user_id: Option<Uuid>,
}

pub trait CredentialStore {
    fn is_persistent(&self) -> bool;
    fn load(&self) -> CoreResult<Option<StoredCredentials>>;
    fn save(&self, creds: &StoredCredentials) -> CoreResult<()>;
    fn clear(&self) -> CoreResult<()>;
}

pub trait TaskExecutor {
    fn is_multithreaded(&self) -> bool;
    fn run_offloaded(&self, task: Box<dyn FnOnce() + Send + 'static>);
}
