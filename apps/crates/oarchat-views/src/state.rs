//! Unified reactive client state (`ClientStore`) shared 100% between
//! Desktop Floating Island (`>= 900pt`), Mobile Hub (`< 900pt`), and Web.
use crate::live_api;
use chrono::{DateTime, Utc};
use nsh_core::element::{ImageSrc, create_root};
use nsh_core::prelude::*;
use oarchat_core::{
    ChannelNotifyLevel, FocusModeState, NotificationDecision, NotificationPolicy, QuietHours,
    StoredCredentials, effective_channel_notify_level,
};
use oarchat_i18n::Locale;
use oarchat_i18n::api_error_text::api_error_text;
use oarchat_i18n::formatters::{
    format_date_divider, format_date_divider_local, format_local_date, format_local_short_datetime,
};
use oarchat_protocol::Utf16Offset;
use oarchat_protocol::models::{
    AttachmentRequest, AuthResponse, ChannelCategoryDto, ChannelDto, DraftMentionDto, MessageDto,
    ReactionDto, UserDto, WsServerEvent,
};
use oarchat_theme::OpsToastTone;
use oarchat_ui::{ViewportProfile, ZoomViewportState};
use serde::{Deserialize, Serialize};
use std::borrow::Borrow;
use std::collections::{HashMap, HashSet, VecDeque};
use std::hash::{Hash, Hasher};
use std::sync::Arc;
use std::time::Duration;
use uuid::Uuid;

pub(crate) type ChannelStubTuple = (Uuid, String, String);

macro_rules! pub_consts {
    ($($name:ident : $ty:ty = $val:expr;)*) => { $(pub const $name: $ty = $val;)* };
}
pub_consts! {
    MAX_RESOLVED_FILE_URL_CACHE: usize = 128;
    MAX_RESOLVED_FILE_URL_BYTES: usize = 32 * 1024 * 1024;
    MAX_RESOLVED_AVATAR_URL_CACHE: usize = 256;
    MAX_RESOLVED_AVATAR_URL_BYTES: usize = 24 * 1024 * 1024;
    MAX_THUMBHASH_URI_CACHE: usize = 256;
    MAX_THUMBHASH_BYTES: usize = 4 * 1024 * 1024;
    MAX_PARSED_MARKDOWN_CACHE: usize = 512;
    MAX_LINK_PREVIEW_CACHE: usize = 256;
    MAX_LINK_PREVIEW_BYTES: usize = 16 * 1024 * 1024;
    MAX_UNFURL_NEGATIVE_CACHE: usize = 512;
    MAX_MEDIA_NEGATIVE_CACHE: usize = 512;
    MAX_CACHED_CHANNELS_IN_RAM: usize = 6;
    MAX_MESSAGES_PER_CHANNEL_IN_RAM: usize = 400;
    MAX_AUDIT_LOGS_IN_RAM: usize = 1_000;
    MAX_EPHEMERAL_UI_SET: usize = 512;
    MAX_MEDIA_FETCH_QUEUE: usize = 512;
    MAX_UNFURL_QUEUE: usize = 128;
    MAX_THUMBHASH_QUEUE: usize = 256;
    MAX_ATTACHMENTS_PER_MSG: usize = 10;
    DEFAULT_MAX_MESSAGE_CHARS: usize = 40_000;
    MAX_UPLOAD_BYTES: u64 = 500 * 1024 * 1024;
    MAX_SERVER_CONFIGURED_UPLOAD_BYTES: u64 = 2048 * 1024 * 1024;
    MAX_AVATAR_UPLOAD_BYTES: u64 = 2 * 1024 * 1024;
    MAX_AVATAR_SOURCE_BYTES: u64 = 40 * 1024 * 1024;
    MAX_IMPORT_ARCHIVE_BYTES: u64 = 128 * 1024 * 1024;
    IMPORT_STAGING_FLOOR_BYTES: u64 = 1024 * 1024;
    MAX_NOTEBOOK_MD_IMPORT_BYTES: u64 = 4 * 1024 * 1024;
    LOCAL_DEFAULT_CHANNELS_CATEGORY_ID: Uuid = Uuid::from_u128(0x0000_0000_0000_4000_8000_0000_0000_0001);
    LOCAL_DEFAULT_DIRECT_CATEGORY_ID: Uuid = Uuid::from_u128(0x0000_0000_0000_4000_8000_0000_0000_0002);
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConnectionUiState {
    Online,
    /// Quietly establishing/restoring connection during the startup/resume grace window.
    ConnectingQuiet,
    /// Still connecting after the quiet grace window elapsed (low-noise "Connecting" cue).
    ConnectingVisible,
    /// WebSocket reconnected and catch-up sync is still running after a short quiet threshold.
    SyncingVisible,
    /// Confirmed offline (OS reports `NetworkKind::None`, repeated failures, or disconnected idle).
    Offline,
}

#[inline]
pub fn current_os_network() -> nsh_core::platform::Network {
    if nsh_core::prelude::try_os().is_some() {
        nsh_core::prelude::network()
    } else {
        nsh_core::platform::Network::default()
    }
}

pub fn format_grouped_usize(n: usize) -> String {
    let digits = n.to_string();
    let len = digits.len();
    if len <= 3 {
        return digits;
    }
    let mut out = String::with_capacity(len + (len - 1) / 3);
    for (i, ch) in digits.chars().enumerate() {
        if i > 0 && (len - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

/// Detects whether `text` ends inside an unclosed CommonMark fenced code block.
/// Returns `Some((fence_char, fence_len, opening_line))` (e.g., `('`', 3, "```rust")`).
fn active_markdown_fence(text: &str) -> Option<(char, usize, String)> {
    let mut open: Option<(char, usize, String)> = None;
    for line in text.lines() {
        let trimmed_lead = line.trim_start_matches(' ');
        let lead_spaces = line.len().saturating_sub(trimmed_lead.len());
        if lead_spaces > 3 {
            continue;
        }
        let first = trimmed_lead.chars().next();
        if !matches!(first, Some('`' | '~')) {
            continue;
        }
        let ch = first.unwrap();
        let run_len = trimmed_lead.chars().take_while(|&c| c == ch).count();
        if run_len < 3 {
            continue;
        }
        let after = &trimmed_lead[run_len..];
        if let Some((open_ch, open_len, _)) = &open {
            if ch == *open_ch && run_len >= *open_len && after.trim().is_empty() {
                open = None;
            }
        } else {
            // Backtick info strings cannot contain backticks per CommonMark.
            if ch == '`' && after.contains('`') {
                continue;
            }
            let open_line = format!(
                "{}{}",
                std::iter::repeat_n(ch, run_len).collect::<String>(),
                after.trim_end()
            );
            open = Some((ch, run_len, open_line));
        }
    }
    open
}

fn is_closing_fence_line(line: &str, open_ch: char, open_len: usize) -> bool {
    let trimmed_lead = line.trim_start_matches(' ');
    let lead_spaces = line.len().saturating_sub(trimmed_lead.len());
    if lead_spaces > 3 {
        return false;
    }
    let run_len = trimmed_lead.chars().take_while(|&c| c == open_ch).count();
    run_len >= open_len && trimmed_lead[run_len..].trim().is_empty()
}

/// Splits an oversized message into sequential chunks `<= max_chars` (by Unicode scalar count),
/// preferring paragraph (`\n\n`), line (`\n`), and whitespace boundaries before falling back to
/// exact char boundaries. Preserves Markdown fenced code blocks across chunk boundaries by
/// closing an open fence at the end of chunk N and reopening the exact ` ```lang ` header on
/// chunk N+1. Never panics on CJK/emoji UTF-8 input.
pub fn split_long_message_chunks(text: &str, max_chars: usize) -> Vec<String> {
    let limit = max_chars.max(1);
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }
    if trimmed.chars().count() <= limit {
        return vec![trimmed.to_string()];
    }
    let mut out = Vec::new();
    let mut rest = trimmed;
    let mut carry_fence: Option<(char, usize, String)> = None;

    while !rest.is_empty() {
        // If we are carrying an open fence and the remaining text immediately begins with its
        // closing fence line, consume that closing line instead of emitting an empty code block.
        if let Some((fch, flen, _)) = carry_fence {
            let first_line = rest.lines().next().unwrap_or("");
            if is_closing_fence_line(first_line, fch, flen) {
                rest = rest[first_line.len()..].trim_start_matches(['\r', '\n']);
                carry_fence = None;
                continue;
            }
        }

        let prefix = carry_fence
            .as_ref()
            .map(|(_, _, open_line)| format!("{open_line}\n"))
            .unwrap_or_default();
        let prefix_chars = prefix.chars().count();
        let body_limit = limit.saturating_sub(prefix_chars).max(1);

        if rest.chars().count() <= body_limit {
            let tail = rest.trim_end();
            if !tail.is_empty() {
                let mut combined = format!("{prefix}{tail}");
                if let Some((fch, flen, _)) = active_markdown_fence(&combined) {
                    let close = format!("\n{}", std::iter::repeat_n(fch, flen).collect::<String>());
                    if combined.chars().count() + close.chars().count() <= limit {
                        combined.push_str(&close);
                    }
                }
                out.push(combined);
            }
            break;
        }

        // Only reserve room for a closing fence (`\n``` `) when inside a carried fence or when
        // the current window actually opens a fenced code block, so plain-text/CJK splits use
        // the full `limit` budget cleanly.
        let full_end_byte = rest
            .char_indices()
            .nth(body_limit)
            .map_or(rest.len(), |(idx, _)| idx);
        let full_win = &rest[..full_end_byte];
        let needs_fence_reserve =
            carry_fence.is_some() || full_win.contains("```") || full_win.contains("~~~");
        let reserve_close = if needs_fence_reserve {
            carry_fence.as_ref().map_or(4, |(_, flen, _)| flen + 1)
        } else {
            0
        };
        let eff_body_limit = if reserve_close > 0 && body_limit > reserve_close + 8 {
            body_limit - reserve_close
        } else {
            body_limit
        };
        let min_split_chars = (eff_body_limit * 2 / 5).max(1);
        let min_ws_chars = (eff_body_limit / 2).max(1);

        let end_byte = rest
            .char_indices()
            .nth(eff_body_limit)
            .map_or(rest.len(), |(idx, _)| idx);
        let win = &rest[..end_byte];
        let mut chosen: Option<(usize, usize)> = None;

        if let Some(pos) = win.rfind("\n\n")
            && win[..pos].chars().count() >= min_split_chars
        {
            chosen = Some((pos, pos + 2));
        }
        if chosen.is_none()
            && let Some(pos) = win.rfind('\n')
            && win[..pos].chars().count() >= min_split_chars
        {
            chosen = Some((pos, pos + 1));
        }
        if chosen.is_none()
            && let Some((pos, ch)) = win.char_indices().rev().find(|(_, c)| c.is_whitespace())
            && win[..pos].chars().count() >= min_ws_chars
        {
            chosen = Some((pos, pos + ch.len_utf8()));
        }

        let (cut_end, next_start) = chosen.unwrap_or((end_byte, end_byte));
        let piece = rest[..cut_end].trim_end();
        let mut chunk_str = if prefix.is_empty() {
            piece.to_string()
        } else {
            format!("{prefix}{piece}")
        };
        let open_after = active_markdown_fence(&chunk_str);
        if let Some((fch, flen, ref _open_line)) = open_after {
            let close = format!("\n{}", std::iter::repeat_n(fch, flen).collect::<String>());
            chunk_str.push_str(&close);
        }
        if !piece.is_empty() {
            out.push(chunk_str);
        }
        carry_fence = open_after;

        let advance = next_start.max(1);
        rest = rest[advance..].trim_start_matches(['\r', '\n']);
        if chosen.is_some() && !rest.is_empty() && piece.is_empty() {
            // Safeguard against leading separator strips
            rest = rest.trim_start();
        }
    }
    out
}

/// Suggests a semantic filename and MIME type when converting a long draft/paste into a snippet file.
pub fn suggest_long_message_snippet_file(text: &str) -> (String, String) {
    let t = text.trim();
    if ((t.starts_with('{') && t.ends_with('}')) || (t.starts_with('[') && t.ends_with(']')))
        && serde_json::from_str::<serde_json::Value>(t).is_ok()
    {
        return ("payload.json".to_string(), "application/json".to_string());
    }
    if t.contains("diff --git ") || (t.contains("--- ") && t.contains("+++ ") && t.contains("@@ "))
    {
        return ("changes.diff".to_string(), "text/x-diff".to_string());
    }
    let log_hits = t
        .lines()
        .take(30)
        .filter(|line| {
            let l = line.trim();
            l.contains("[ERROR]")
                || l.contains("[WARN]")
                || l.contains("[INFO]")
                || l.starts_with("ERROR ")
                || l.starts_with("WARN ")
                || l.starts_with("Traceback (most recent call last):")
                || l.starts_with("stack backtrace:")
                || (l.len() > 20
                    && l.as_bytes().get(4) == Some(&b'-')
                    && l.as_bytes().get(7) == Some(&b'-')
                    && (l.as_bytes().get(10) == Some(&b'T') || l.as_bytes().get(10) == Some(&b' ')))
        })
        .count();
    if log_hits >= 2
        || t.contains("Traceback (most recent call last):")
        || t.contains("stack backtrace:")
    {
        return ("output.log".to_string(), "text/plain".to_string());
    }
    let suggested = oarchat_markdown::suggest_code_filename(t);
    let lower = suggested.to_ascii_lowercase();
    if !matches!(lower.as_str(), "snippet.txt" | "code.txt" | "paste.txt") {
        let mime = if lower.ends_with(".json") {
            "application/json"
        } else if lower.ends_with(".md") {
            "text/markdown"
        } else if lower.ends_with(".diff") || lower.ends_with(".patch") {
            "text/x-diff"
        } else {
            "text/plain"
        };
        return (suggested, mime.to_string());
    }
    let md_hits = t
        .lines()
        .take(30)
        .filter(|line| {
            let s = line.trim_start();
            s.starts_with("# ")
                || s.starts_with("## ")
                || s.starts_with("### ")
                || s.starts_with("- [ ] ")
                || s.starts_with("- [x] ")
                || s.starts_with("| ---")
                || s.starts_with("```")
        })
        .count();
    if md_hits >= 2 {
        return ("notes.md".to_string(), "text/markdown".to_string());
    }
    ("message-snippet.txt".to_string(), "text/plain".to_string())
}

/// Extracts a bounded multi-line snippet head (`<= max_lines` lines) and total line count
/// for the Discord/Slack-style inline snippet preview card in the chat stream.
pub fn extract_snippet_preview_lines(raw: &str, max_lines: usize) -> (String, usize) {
    let normalized = raw.replace("\r\n", "\n").replace('\r', "\n");
    let lines: Vec<&str> = normalized.lines().collect();
    let total_lines = lines.len();
    let take_n = max_lines.max(1);
    let mut out_lines: Vec<String> = Vec::with_capacity(take_n.min(total_lines));
    for line in lines.into_iter().take(take_n) {
        if line.chars().count() > 160 {
            let truncated: String = line.chars().take(159).collect();
            out_lines.push(format!("{truncated}\u{2026}"));
        } else {
            out_lines.push(line.to_string());
        }
    }
    while out_lines.last().is_some_and(|l| l.trim().is_empty()) && out_lines.len() > 1 {
        out_lines.pop();
    }
    (out_lines.join("\n"), total_lines)
}

pub(crate) const CONNECTION_GRACE_MS: u64 = 2_500;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UploadQuotaBlockReason {
    SingleFileLimitExceeded,
    WorkspaceStorageExceeded,
    WorkspaceFrozen,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UploadQuotaSource {
    ChatAttachment,
    NotebookImage,
    NotebookMarkdown,
    AvatarPhoto,
    ImportArchive,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ChannelReadSyncState {
    pub confirmed_seq: i64,
    pub inflight_seq: i64,
    pub failed_seq: i64,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ReactionPickerAnchor {
    #[default]
    None,
    HoverBar,
    ReactionAddChip,
    ContextMenu,
    ThreadContextMenu,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EmojiMemoryRecord {
    pub emoji: String,
    pub count: u32,
    pub last_used_ms: i64,
}

fn is_zero_i64(v: &i64) -> bool {
    *v == 0
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct PersistedEmojiMemory {
    #[serde(default)]
    pub(crate) v: u8,
    #[serde(default)]
    pub(crate) skin_tone: String,
    #[serde(default, skip_serializing_if = "is_zero_i64")]
    pub(crate) skin_tone_updated_ms: i64,
    #[serde(default)]
    pub(crate) items: Vec<EmojiMemoryRecord>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ComposerScope {
    Main,
    Thread,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ComposerUploadPhase {
    Queued,
    Preparing,
    Uploading,
    Finalizing,
    Failed,
}

/// Exact message origin (channel + message + optional thread root) carried by
/// open media/file preview overlays so "Jump to original message" never lands
/// on a forwarded copy and still opens uncached thread replies from Files view.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PreviewOrigin {
    pub channel_id: Uuid,
    pub message_id: Uuid,
    pub parent_id: Option<Uuid>,
}

#[derive(Debug, Clone)]
pub struct ComposerUploadItem {
    pub id: Uuid,
    pub name: String,
    pub mime: String,
    pub size_bytes: u64,
    pub uploaded_bytes: u64,
    pub phase: ComposerUploadPhase,
    pub progress_pct: Option<u8>,
    pub preview_uri: Option<SharedString>,
    pub error_text: Option<String>,
    pub retry_bytes: Option<Arc<Vec<u8>>>,
}

impl ComposerUploadItem {
    pub fn is_active(&self) -> bool {
        self.phase != ComposerUploadPhase::Failed
    }

    pub fn is_image_upload(&self) -> bool {
        !crate::attachments::is_video_attachment(&self.name, &self.mime)
            && (self.preview_uri.is_some()
                || crate::attachments::is_raster_image_attachment(&self.name, &self.mime))
    }
}

impl PartialEq for ComposerUploadItem {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id
            && self.name == other.name
            && self.mime == other.mime
            && self.size_bytes == other.size_bytes
            && self.uploaded_bytes == other.uploaded_bytes
            && self.phase == other.phase
            && self.progress_pct == other.progress_pct
            && self.preview_uri == other.preview_uri
            && self.error_text == other.error_text
            && self.retry_bytes.is_some() == other.retry_bytes.is_some()
    }
}

impl Eq for ComposerUploadItem {}

/// Per-channel or per-thread stashed composer attachment & active-upload draft
/// preserved across channel/thread switches so background uploads continue smoothly.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ChannelAttachmentDraft {
    pub channel_id: Uuid,
    pub pending_attachments: Vec<AttachmentItem>,
    pub upload_items: Vec<ComposerUploadItem>,
    pub uploading_files: Vec<(Uuid, String)>,
}

impl ChannelAttachmentDraft {
    pub fn is_empty(&self) -> bool {
        self.pending_attachments.is_empty()
            && self.upload_items.is_empty()
            && self.uploading_files.is_empty()
    }
}

/// Compact summary rendered in desktop sidebar & mobile channel/DM rows for
/// background uploads or staged attachments.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ChannelAttachmentBadgeSummary {
    pub active_uploads: usize,
    pub avg_progress_pct: u8,
    pub ready_count: usize,
    pub failed_count: usize,
}

impl ChannelAttachmentBadgeSummary {
    pub fn is_empty(self) -> bool {
        self.active_uploads == 0 && self.ready_count == 0 && self.failed_count == 0
    }
}
pub fn is_local_placeholder_category_id(id: Uuid) -> bool {
    id == LOCAL_DEFAULT_CHANNELS_CATEGORY_ID || id == LOCAL_DEFAULT_DIRECT_CATEGORY_ID
}

macro_rules! define_types {
    (
        @copy_enums { $( $ce:ident { $($cv:tt)* } )* }
        @eq_enums { $( $ee:ident { $($ev:tt)* } )* }
        @clone_structs { $( $cs:ident { $( $cf:ident : $ct:ty ),* $(,)? } )* }
        @eq_structs { $( $es:ident { $( $ef:ident : $et:ty ),* $(,)? } )* }
        @def_eq_structs { $( $ds:ident { $( $df:ident : $dt:ty ),* $(,)? } )* }
        @copy_def_eq_structs { $( $cds:ident { $( $cdf:ident : $cdt:ty ),* $(,)? } )* }
    ) => {
        $( #[derive(Debug, Clone, Copy, PartialEq, Eq)] pub enum $ce { $($cv)* } )*
        $( #[derive(Debug, Clone, PartialEq, Eq)] pub enum $ee { $($ev)* } )*
        $( #[derive(Debug, Clone)] pub struct $cs { $( pub $cf: $ct, )* } )*
        $( #[derive(Debug, Clone, PartialEq, Eq)] pub struct $es { $( pub $ef: $et, )* } )*
        $( #[derive(Debug, Clone, PartialEq, Eq, Default)] pub struct $ds { $( pub $df: $dt, )* } )*
        $( #[derive(Debug, Clone, Copy, PartialEq, Eq, Default)] pub struct $cds { $( pub $cdf: $cdt, )* } )*
    };
}

define_types! {
    @copy_enums {
        EndpointRegion { LocalDev, Global, ChinaMainland }
        LocalePreference { System, ZhCn, En }
        ThemePreference { System, Light, Dark }
        MessageDensity { Cozy, Compact }
        AuthStage { Restoring, SignIn, Register, VerifyEmail, ForgotPassword, ResetPassword, Authenticated }
        RailView { Home, Mentions, Threads, Files, Saved, Later, Notebook, Support, Analytics, Apps }
        WorkspaceAppId { Issues, Pulse, Beacon }
        WorkspaceAppCategory { All, Workflow, Growth, Ops }
        AppsViewMode { Grid, List }
        MobileTab { Home, Dms, Threads, Me }
        MobileMessagesSegment { Directs, Mentions }
        ThreadsFilter { All, Unread, Following }
        WorkspaceOverviewSubView { Sso, Scim, WhiteLabel }
        FilesViewMode { List, Grid }
        FilesSortOrder { Newest, Oldest, Largest, NameAsc }
        RightPanel { None, Thread, Members, Files, Pinned, ChannelSettings, ChannelNotebook, ChannelIssues }
        MembersFilter { All, Online, Admins }
        SearchCategory { All, Messages, Channels, Members }
        SettingsSection { Account, Notifications, Appearance, Messages, Privacy, Language, Shortcuts, About, Workspace, Billing, Members, LiveSupport, Developer, DataExport, AuditLogs }
        DesktopUpdateChannel { Stable, Beta }
        SidebarDragPayload { Channel(Uuid), Direct(Uuid), Category(Uuid) }
        SidebarDropTarget {
            ChannelRow { source: SidebarDragPayload, target_channel_id: Uuid, category_id: Uuid, after: bool },
            DirectRow { source: SidebarDragPayload, target_channel_id: Uuid, after: bool },
            CategoryBucket { source: SidebarDragPayload, category_id: Uuid },
            CategoryEdge { source: SidebarDragPayload, target_category_id: Uuid, after: bool },
        }
    }
    @eq_enums {
        PendingPostAuthAction {
            CreateWorkspace,
            OpenBilling { checkout: Option<String> },
            VerifyEmail { token: String },
        }
        OrphanFileDeleteStatus { Pending, Retrying, Failed }
        ComposerEditorAction {
            Focus,
            InsertText(String),
            InsertLink { label: String, url: String },
            ToggleMode(oarchat_markdown::MarkdownMode),
            InsertBlock(crate::composer::ComposerBlockKind),
            InsertMentionTrigger,
            ApplyMention { label: String, member: Option<(Uuid, String)> },
            ApplyMentions(Vec<(String, Option<(Uuid, String)>)>),
            InsertMemberMention { user_id: Uuid, display_name: String, focus: bool },
        }
        ActiveOverlay {
            CreateChannel, InviteWorkspace, WorkspaceRename, ConfirmDeleteMessage(Uuid), ConfirmSignOut, ConfirmClearCache,
            CustomStatusSheet, MobileFocusSheet, MessageActionSheet(Uuid), MentionActionSheet(Uuid), LaterActionSheet(Uuid), SavedActionSheet(Uuid), PinnedActionSheet(Uuid), ThreadActionSheet(Uuid), ConfirmMarkAllThreadsRead, ConfirmMarkAllMentionsRead, ConfirmMarkAllDmsRead, ConfirmClearComposerAttachments { scope: ComposerScope, channel_id: Uuid, thread_root_id: Option<Uuid> }, EmojiPicker, FreeCopyDialog { body: String, into_thread: bool },
            ImageLightbox {
                file_id: Option<Uuid>,
                title: String,
                url: Option<SharedString>,
                size_bytes: u64,
                width: Option<u32>,
                height: Option<u32>,
                gallery: Vec<AttachmentItem>,
                index: usize,
                origin: Option<PreviewOrigin>,
            },
            FilePreview {
                file_id: Option<Uuid>,
                name: String,
                mime: String,
                size_bytes: u64,
                snippet: String,
                origin: Option<PreviewOrigin>,
            },
            VideoPlayer {
                file_id: Option<Uuid>,
                title: String,
                url: Option<SharedString>,
                size_bytes: u64,
                origin: Option<PreviewOrigin>,
            },
            ForwardAttachment {
                file_id: Uuid,
                name: String,
                mime: String,
                size_bytes: u64,
                width: Option<u32>,
                height: Option<u32>,
                thumbhash: Option<String>,
            },
            WebShareReady {
                file_id: Uuid,
                name: String,
                mime: String,
                size_bytes: u64,
                width: Option<u32>,
                height: Option<u32>,
                thumbhash: Option<String>,
            },
            AvatarCrop, AvatarActionSheet, ConfirmRemoveAvatar, StartDirectMessage, ChannelDirectory,
            QuietHourPicker { is_start: bool },
            ChannelNotifyLevelSheet { channel_id: Uuid, title: String },
            VerifyEmail, ChangePassword, ForgotPassword,
            ManageSessions, InviteQrCode { code: String, url: String }, EditProfileName, EditProfileTitle,
            ChannelWebhooks, CreateWorkspace, JoinWorkspace, InsertLink,
            ExpandedTable(oarchat_markdown::TableData), MobileQuickActions, MobileComposerPlusTray, MobileThreadPlusTray, MediaStaging, MobileCameraModeSheet(ComposerScope), CameraPermissionDenied { is_ios: bool, scope: ComposerScope }, MentionPicker,
            ChannelSettings(Uuid), CreateCategory,
            RenameCategory { category_id: Uuid, name: String },
            ConfirmDeleteCategory { category_id: Uuid, name: String },
            ConfirmRemoveMember { user_id: Uuid, name: String },
            ConfirmDeactivateMember { user_id: Uuid, name: String },
            ConfirmPromoteAdmin { user_id: Uuid, name: String },
            ConfirmLeaveChannel { channel_id: Uuid, name: String },
            ConfirmLeaveGroupDm { channel_id: Uuid, name: String },
            ConfirmClearDmHistory { channel_id: Uuid, name: String },
            ConfirmDeleteChannel { channel_id: Uuid, name: String },
            ConfirmRevokeSession { session_id: String, device_label: String },
            ConfirmRevokeOtherSessions,
            ConfirmRevokeWebhook { webhook_id: Uuid, name: String },
            ConfirmResetInvite { invite_id: String },
            ConfirmRevokeInvite { invite_id: String },
            ConfirmForfeitFoundingLock { plan_code: String, founding_price: String, target_plan_label: String },
            CreateWorkspaceExport { preset_public: bool },
            ExportChannel { channel_id: Uuid, name: String },
            RequestPersonalExport,
            CreateSiemToken,
            SiemTokenCreated { workspace_id: Uuid, name: String, token: String },
            ConfirmCancelExport { job_id: Uuid, label: String },
            ConfirmRevokeSiemToken { token_id: Uuid, name: String },
            InviteGuest,
            ConfirmRevokeGuest { user_id: Uuid, name: String },
            ConfirmRevokeScimToken { token_id: Uuid, name: String },
            WorkspaceSsoConfig,
            WorkspaceScimTokens,
            WorkspaceWhiteLabel,
            ConnectIntegration { provider: String },
            ImportWizard { source: String },
            ConfirmCancelImport { job_id: Uuid, label: String },
            ConfirmRollbackImport { job_id: Uuid, label: String },
            ChannelContextMenu(Uuid), MemberActionSheet(Uuid), MemberProfile(Uuid),
            AuditFilterSheet,
            FileActionSheet(Uuid),
            ConfirmDeleteFile { file_id: Uuid, name: String },
            FilesChannelPickerSheet,
            FilesSortPickerSheet,
            LinkActionSheet { url: String, collapse_key: Option<String>, collapsed: bool },
            UploadQuotaBlocked(Box<UploadQuotaBlockState>),
            DesktopUpdateDialog,
            NotebookSecurity,
            NotebookForgotPassword,
            NotebookShare(Uuid),
            NotebookNewTemplate,
            ScheduledMessages,
            ScheduleComposer { channel_id: Uuid, parent_id: Option<Uuid> },
            ConfirmDeleteScheduled { schedule_id: Uuid },
            ConfirmRotateEmailInbox { channel_id: Uuid },
            CreateBot,
            EditBot { bot_id: Uuid },
            BotTokenOnce { name: String, token: String, signing_secret: Option<String> },
            ConfirmRotateBotToken { bot_id: Uuid, name: String },
            ConfirmRevokeBot { bot_id: Uuid, name: String },
            CreateSlashCommand,
            EditSlashCommand { command_id: Uuid },
            SlashSecretOnce { command: String, secret: String },
            ConfirmRotateSlashSecret { command_id: Uuid, command: String },
            ConfirmDeleteSlashCommand { command_id: Uuid, command: String },
            NotebookMoreSheet(Uuid),
            NotebookFolderEditor {
                folder_id: Option<Uuid>,
                preset_parent_id: Option<Uuid>,
                auto_move_note_id: Option<Uuid>,
            },
            ConfirmDeleteNotebookFolder(Uuid),
            NotebookMoveToFolder(Uuid),
            NotebookFolderActionsSheet(Uuid),
            NotebookImageLightbox {
                items: Vec<oarchat_core::NoteImageItem>,
                index: usize,
            },
            ConfirmTrashNotebookNote(Uuid),
            ConfirmDestroyNotebookNote(Uuid),
            ConfirmDeleteNotebookBlock {
                note_id: Uuid,
                block_id: String,
            },
            ConfirmDeleteNotebookImage {
                note_id: Uuid,
                block_id: String,
                image_id: String,
            },
            ConfirmResetNotebookVault,
        }
    }
    @clone_structs {
        MediaFetchJob { file_id: Uuid, variant: MediaVariant, mime: String, high_priority: bool, is_avatar: bool, session_gen: u64, workspace_gen: u64, cache_gen: u64 }
        CachedMarkdownEntry { content: Arc<oarchat_markdown::ParsedMessageContent>, preview_urls: Arc<Vec<String>> }
        PinSyncState {
            channel_id: Uuid,
            in_flight: bool,
            in_flight_gen: u64,
            latest_gen: u64,
            desired: Option<bool>,
            server_observed: Option<bool>,
            baseline_pinned: bool,
            baseline_item: Option<ChatMessageItem>,
            baseline_meta: Option<PinnedMeta>,
        }
    }
    @eq_structs {
        RejectedUploadFile {
            name: String,
            size_bytes: Option<u64>,
            reason: UploadQuotaBlockReason,
        }
        UploadQuotaBlockState {
            source: UploadQuotaSource,
            primary_reason: UploadQuotaBlockReason,
            rejected_files: Vec<RejectedUploadFile>,
            accepted_count: usize,
            limit_bytes: u64,
            required_bytes: Option<u64>,
            storage_used_bytes: Option<u64>,
            storage_quota_bytes: Option<u64>,
            remaining_storage_bytes: Option<u64>,
            plan_tier: Option<String>,
            next_upgrade_max_file_bytes: Option<u64>,
            can_manage_billing: bool,
            self_hosted_unrestricted: bool,
            billing_enabled: bool,
        }
        WorkspaceStorageSnapshot {
            used_bytes: u64,
            reserved_bytes: u64,
            quota_bytes: u64,
            remaining_bytes: u64,
            max_upload_bytes: u64,
            is_frozen: bool,
            plan_tier: String,
            next_upgrade_max_file_bytes: Option<u64>,
            can_manage_billing: bool,
            self_hosted_unrestricted: bool,
            billing_enabled: bool,
        }
        OrphanFileDeleteRecord { file_id: Uuid, session_gen: u64, attempts: u32, status: OrphanFileDeleteStatus, last_error: Option<String> }
        ChannelNotifySyncState { in_flight: bool, pending_level: Option<String>, confirmed_level: String, seq: u64 }
        ActiveChannelMeta { id: Uuid, name: String, topic: String, kind: String, is_default: bool, can_manage: bool, pinned_count: u32, notify_level: String }
        WorkspaceItem { id: Uuid, name: String, slug: String, role: String, plan: String, member_count: u32 }
        ChannelLastMessagePreviewItem {
            seq: i64,
            sender_id: Option<Uuid>,
            sender_name: String,
            text: String,
            attachment_kind: Option<String>,
            attachment_count: u32,
        }
        ChannelParticipantItem {
            id: Uuid,
            display_name: String,
            online: bool,
            avatar_url: Option<String>,
            title: Option<String>,
            status_emoji: Option<String>,
            status_text: Option<String>,
            status_expires_at: Option<DateTime<Utc>>,
        }
        ChannelDraftPreview {
            text: String,
            updated_at: DateTime<Utc>,
        }
        ChannelItem {
            id: Uuid,
            name: String,
            topic: String,
            kind: String,
            is_default: bool,
            can_manage: bool,
            unread_count: u32,
            mention_count: u32,
            pinned_count: u32,
            last_seq: i64,
            last_read_seq: i64,
            notify_level: String,
            last_message_at: Option<DateTime<Utc>>,
            last_message_preview: Option<ChannelLastMessagePreviewItem>,
            participants: Vec<ChannelParticipantItem>,
            cleared_before_seq: i64,
            is_group_dm: bool,
        }
        ReactionItem { emoji: String, count: u32, mine: bool }
        AttachmentItem {
            id: Uuid,
            name: String,
            mime: String,
            size_bytes: u64,
            thumbhash: Option<String>,
            width: Option<u32>,
            height: Option<u32>,
        }
        MentionMeta { channel_name: String, unread: bool }
        LaterMeta { channel_name: String, saved_at: DateTime<Utc> }
        SavedMeta { channel_name: String, saved_at: DateTime<Utc> }
        PinnedMeta { channel_name: String, pinned_at: DateTime<Utc> }
        ThreadSummaryMeta {
            channel_name: String,
            last_reply_text: String,
            last_reply_sender_name: String,
            last_reply_sender_id: Option<Uuid>,
            last_reply_attachment_kind: Option<String>,
            last_reply_seq: i64,
            last_reply_id: Option<Uuid>,
            last_reply_at: DateTime<Utc>,
            following: bool,
            participant_ids: Vec<Uuid>,
            participant_names: Vec<String>,
        }
        MessageQuoteItem { message_id: Uuid, sender_id: Option<Uuid>, sender_name: String, text: String, attachment_count: u32 }
        MessageEditSnapshot { body: String, edited: bool, edited_at: Option<DateTime<Utc>> }
        ChatMessageItem {
            id: Uuid, client_key: Option<Uuid>, seq: i64, channel_id: Uuid, parent_id: Option<Uuid>, sender_id: Option<Uuid>,
            sender_name: String, sender_title: Option<String>, sender_avatar_url: Option<String>,
            is_webhook: bool, reply_to: Option<MessageQuoteItem>, body: String, created_at: DateTime<Utc>,
            date_group: String, edited: bool, edited_at: Option<DateTime<Utc>>, pinned: bool, saved: bool, pending_outbox: bool,
            reply_count: u32, reactions: Vec<ReactionItem>, attachments: Vec<AttachmentItem>,
        }
        MemberItem {
            id: Uuid, display_name: String, email: String, role: String, title: String,
            status_emoji: Option<String>, status_text: Option<String>, status_expires_at: Option<DateTime<Utc>>,
            avatar_url: Option<String>, online: bool, last_active: String,
            last_active_at: Option<DateTime<Utc>>, deactivated: bool,
        }
        AuditLogItem {
            id: String, actor_id: Option<Uuid>, actor: String, actor_avatar_url: Option<String>,
            verb_key: String, target: String, target_type: String, target_id: String,
            timestamp: String, date_group: String, created_at_dt: Option<DateTime<Utc>>, category: String,
            event_code: String, ip: String, detail: String, meta_json: String, raw_json: String,
        }
        WorkspaceFileItem {
            id: Uuid,
            name: String,
            mime: String,
            size_bytes: u64,
            created_at: DateTime<Utc>,
            uploader_id: Option<Uuid>,
            uploader: String,
            uploader_avatar_url: Option<String>,
            channel_id: Option<Uuid>,
            channel_kind: Option<String>,
            channel_name: String,
            message_id: Option<Uuid>,
            parent_id: Option<Uuid>,
        }
        FileOriginInfo {
            channel_id: Uuid,
            message_id: Uuid,
            parent_id: Option<Uuid>,
            sender_name: String,
            channel_name: String,
            created_at: DateTime<Utc>,
        }
        WorkspaceInviteItem {
            id: String, code: String, role: String, invite_url: String, used_count: u32,
            max_uses: Option<u32>, expires_at: String, expires_at_dt: Option<DateTime<Utc>>, active: bool,
            target_email: Option<String>, note: Option<String>, creator_name: Option<String>,
        }
        ChannelCategoryItem { id: Uuid, name: String, kind: String, name_is_default: bool, channel_ids: Vec<Uuid>, collapsed: bool }
        WebhookItem { id: Uuid, channel_id: Uuid, name: String, url: String, created_at: String }
        EphemeralMessageItem {
            id: Uuid,
            channel_id: Uuid,
            sender_name: String,
            icon_emoji: Option<String>,
            text: String,
            card: Option<oarchat_protocol::StructuredCardDto>,
            created_at: DateTime<Utc>,
        }
        LinkPreviewItem {
            url: String,
            title: String,
            description: String,
            site_name: String,
            host: String,
            provider: String,
            image_url: Option<String>,
            image_width: Option<u32>,
            image_height: Option<u32>,
            image_kind: Option<String>,
            avatar_url: Option<String>,
        }
        OAuthProviderItem { id: String, label: String, authorize_url: String }
        DeviceSessionItem { id: String, device_name: String, platform: String, ip: String, last_used_at: Option<DateTime<Utc>>, current: bool }
        ExportJobItem {
            id: Uuid, scope: String, format: String, status: String, progress_pct: i32,
            requester_name: String, file_name: String, size_bytes: u64, message_count: u64,
            channel_count: u64, file_count: u64, encrypted: bool, created_label: String,
            expires_label: String, created_at_dt: Option<DateTime<Utc>>, expires_at_dt: Option<DateTime<Utc>>,
            channel_id: Option<Uuid>, channel_name: Option<String>,
            error_message: Option<String>,
        }
        SiemTokenItem {
            id: Uuid, name: String, token_prefix: String, last_used_label: String,
            last_used_at_dt: Option<DateTime<Utc>>,
        }
        ImportJobItem {
            id: Uuid, source: String, status: String, stage: String, progress_pct: i32,
            archive_name: String, archive_size_bytes: u64, include_dms: bool,
            zulip_topic_mode: Option<String>, team_filter: Option<String>,
            channels_imported: u64, messages_imported: u64, files_imported: u64,
            members_created: u64, skipped_count: u64, rollback_available: bool,
            created_label: String, completed_label: Option<String>,
            created_at_dt: Option<DateTime<Utc>>, completed_at_dt: Option<DateTime<Utc>>,
            error_message: Option<String>,
        }
        ImportTeamPreviewItem { slug: String, display_name: String, channel_count: u64, message_count: u64 }
        ImportChannelPreviewItem {
            source_id: String, source_name: String, category_name: Option<String>, kind: String,
            message_count: u64, file_count: u64, conflict_exists: bool,
            default_selected: bool, default_action: String,
            selected: bool, action: String, target_name: String,
        }
        ImportMemberPreviewItem {
            source_id: String, display_name: String, email: Option<String>,
            is_bot: bool, is_deleted: bool, matched_existing: bool,
            default_action: String, action: String,
        }
        ImportPreviewState {
            job_id: Uuid, source: String, archive_name: String, archive_size_bytes: u64,
            encrypted: bool,
            teams: Vec<ImportTeamPreviewItem>, selected_team: Option<String>,
            zulip_topic_mode: String, include_dms: bool,
            channels: Vec<ImportChannelPreviewItem>, members: Vec<ImportMemberPreviewItem>,
            total_messages: u64, total_files: u64, dm_channel_count: u64, warnings: Vec<String>,
        }
        ImportSkippedItem { scope: String, source_ref: String, reason: String }
        ImportReportState {
            job_id: Uuid, channels_imported: u64, messages_imported: u64, files_imported: u64,
            members_created: u64, skipped_count: u64,
            skipped_items: Vec<ImportSkippedItem>, warnings: Vec<String>,
        }
        DraftMention { user_id: Uuid, display_name: String, start: Utf16Offset, length: Utf16Offset }
    }
    @def_eq_structs {
        MemberIndex { id_map: HashMap<Uuid, Arc<MemberItem>>, name_map: HashMap<String, Arc<MemberItem>> }
        MentionNameIndex { current_user_name: String, sorted_members: Vec<(String, Uuid)>, by_first_char: HashMap<char, Vec<usize>> }
        BillingSummary { plan_name: String, plan_tier: String, self_hosted_unrestricted: bool, active_seats: u32, seat_limit: u32, storage_used_mb: u64, storage_limit_mb: u64, renewal_date: String, status: String }
        ExportConsentSummary { consented_members: u32, total_active_members: u32 }
        ExternalChannelUnread { count: u32, max_seq: i64, recent_ids: Vec<Uuid> }
    }
    @copy_def_eq_structs {
        UnreadSummary { total_unread: u32, channel_unread: u32, dm_unread: u32, unread_mentions: u32, unread_threads: u32, mobile_messages_unread: u32, desktop_badge_count: u32 }
        ViewportFlags {
            size_class: oarchat_ui::ShellSizeClass,
            is_compact_shell: bool,
            is_medium_shell: bool,
            is_expanded_shell: bool,
            is_pad_shell: bool,
            is_foldable_dual_pane: bool,
            fold_kind: oarchat_ui::FoldPostureKind,
            duo_vertical_bar: oarchat_ui::VerticalBarSide,
            is_compact_overlay: bool,
            is_touch: bool,
            is_touch_or_compact: bool,
            sidebar_as_drawer: bool,
            right_panel_as_overlay: bool,
            tuck_sidebar_for_right: bool,
            allow_compact_density: bool,
            is_narrow_header: bool,
            is_mobile_compact_avatars: bool,
            win_trailing_controls: bool,
            text_scale_pct: i32,
        }
    }
}

impl RailView {
    /// Returns `true` for Channel Chat (`Home`) and the 5 Home-scoped triage/utility
    /// views (`Mentions`, `Later`, `Threads`, `Files`, `Saved`) hosted inside the
    /// Home sidebar so the channel sidebar stays docked across them without layout jump.
    pub const fn is_home_cluster(self) -> bool {
        matches!(
            self,
            Self::Home | Self::Mentions | Self::Later | Self::Threads | Self::Files | Self::Saved
        )
    }
}

/// Maximum number of workspace apps that can be pinned to the far-left Desktop Icon Rail
/// so the rail remains calm and compact even as many apps are added over time.
pub const MAX_PINNED_RAIL_APPS: usize = 3;

/// Extensible metadata descriptor for a built-in or workspace-installed app inside the Apps module.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WorkspaceAppDescriptor {
    pub id: WorkspaceAppId,
    pub slug: &'static str,
    pub title_key: &'static str,
    pub subtitle_key: &'static str,
    pub description_key: &'static str,
    pub category: WorkspaceAppCategory,
    pub icon: oarchat_ui::TideIcon,
    pub restricted_from_guests: bool,
    /// Whether this app owns secondary navigation that takes over the Desktop
    /// borderless `P::canvas()` sidebar slot (Scheme A). Dashboard / full-width
    /// apps (`Pulse`, `Beacon`) set this to `false` so they open at 100% width.
    pub has_canvas_sidebar: bool,
}

impl WorkspaceAppCategory {
    pub const ALL: &'static [WorkspaceAppCategory] =
        &[Self::All, Self::Workflow, Self::Growth, Self::Ops];

    pub const fn slug(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::Workflow => "workflow",
            Self::Growth => "growth",
            Self::Ops => "ops",
        }
    }

    pub const fn label_key(self) -> &'static str {
        match self {
            Self::All => "appsCategoryAll",
            Self::Workflow => "appsCategoryWorkflow",
            Self::Growth => "appsCategoryGrowth",
            Self::Ops => "appsCategoryOps",
        }
    }
}

impl WorkspaceAppId {
    /// Ordered registry of workspace apps. Adding a future app only requires adding a variant,
    /// registering its descriptor here, and matching it in `apps_view` — keeping the Left Rail clean.
    pub const ALL: &'static [WorkspaceAppId] = &[Self::Issues, Self::Pulse, Self::Beacon];

    pub const fn slug(self) -> &'static str {
        self.descriptor().slug
    }

    pub const fn descriptor(self) -> WorkspaceAppDescriptor {
        match self {
            Self::Issues => WorkspaceAppDescriptor {
                id: Self::Issues,
                slug: "issues",
                title_key: "appsIssuesTitle",
                subtitle_key: "appsIssuesSubtitle",
                description_key: "appsIssuesDescription",
                category: WorkspaceAppCategory::Workflow,
                icon: oarchat_ui::TideIcon::Issues,
                restricted_from_guests: true,
                has_canvas_sidebar: true,
            },
            Self::Pulse => WorkspaceAppDescriptor {
                id: Self::Pulse,
                slug: "pulse",
                title_key: "railAnalytics",
                subtitle_key: "pulseMobileQuickSub",
                description_key: "appsPulseDescription",
                category: WorkspaceAppCategory::Growth,
                icon: oarchat_ui::TideIcon::TrendingUp,
                restricted_from_guests: true,
                has_canvas_sidebar: false,
            },
            Self::Beacon => WorkspaceAppDescriptor {
                id: Self::Beacon,
                slug: "beacon",
                title_key: "appsBeaconTitle",
                subtitle_key: "appsBeaconSubtitle",
                description_key: "appsBeaconDescription",
                category: WorkspaceAppCategory::Ops,
                icon: oarchat_ui::TideIcon::Server,
                restricted_from_guests: true,
                has_canvas_sidebar: false,
            },
        }
    }
}

macro_rules! compact_items {
    ($($item:item)*) => { $($item)* };
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DesktopUnreadConversation {
    pub channel_id: Uuid,
    pub name: String,
    pub is_dm: bool,
    pub is_group_dm: bool,
    pub unread_count: u32,
    pub mention_count: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum InstallBlockedReason {
    #[default]
    None,
    /// Running from a read-only disk image (`/Volumes/...`) or macOS App Translocation.
    ReadOnlyVolume,
    /// Running inside macOS App Sandbox (`APP_SANDBOX_CONTAINER_ID` set), which blocks
    /// writing staging files next to `/Applications/OarChat.app`.
    AppSandboxed,
    /// Installation directory is not writable by the current user (e.g. non-admin `/Applications` or `/usr`).
    PermissionDenied,
    /// Unpackaged development run or missing pinned Ed25519 signing key.
    UnsignedOrDev,
    /// iOS App Store update (redirect to App Store listing per Apple platform guidelines).
    MobileAppStore,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct DesktopUpdateInfo {
    pub version: String,
    pub current_version: String,
    pub notes: Option<String>,
    pub parsed_notes: Option<Arc<oarchat_markdown::ParsedMessageContent>>,
    pub url: String,
    pub can_install: bool,
    pub is_signed: bool,
    pub is_delta: bool,
    pub download_size: Option<u64>,
    pub platform_label: String,
    pub blocked_reason: InstallBlockedReason,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum DesktopUpdateState {
    #[default]
    Idle,
    Checking,
    UpToDate {
        current_version: String,
    },
    Available(DesktopUpdateInfo),
    Downloading {
        info: DesktopUpdateInfo,
        received: u64,
        total: Option<u64>,
    },
    ReadyToRestart(DesktopUpdateInfo),
    Installing(DesktopUpdateInfo),
    Skipped(DesktopUpdateInfo),
    Failed {
        info: Option<DesktopUpdateInfo>,
        message: String,
        fallback_url: String,
    },
}

impl DesktopUpdateChannel {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Stable => "stable",
            Self::Beta => "beta",
        }
    }

    pub fn from_name(raw: &str) -> Self {
        if raw.trim().eq_ignore_ascii_case("beta") {
            Self::Beta
        } else {
            Self::Stable
        }
    }
}

impl DesktopUpdateState {
    pub fn info(&self) -> Option<&DesktopUpdateInfo> {
        match self {
            Self::Available(info)
            | Self::Downloading { info, .. }
            | Self::ReadyToRestart(info)
            | Self::Installing(info)
            | Self::Skipped(info) => Some(info),
            Self::Failed { info, .. } => info.as_ref(),
            Self::Idle | Self::Checking | Self::UpToDate { .. } => None,
        }
    }

    pub fn is_busy(&self) -> bool {
        matches!(
            self,
            Self::Checking | Self::Downloading { .. } | Self::Installing(_)
        )
    }

    pub fn shows_rail_indicator(&self) -> bool {
        matches!(
            self,
            Self::Available(_)
                | Self::Downloading { .. }
                | Self::ReadyToRestart(_)
                | Self::Installing(_)
                | Self::Failed { .. }
        )
    }

    pub fn shows_sidebar_card(&self) -> bool {
        self.shows_rail_indicator()
    }

    pub fn shows_settings_dot(&self) -> bool {
        matches!(self, Self::Available(_) | Self::ReadyToRestart(_))
    }
}

#[derive(Debug, Clone)]
pub struct WorkspaceBillingState(pub Arc<oarchat_protocol::billing::WorkspaceBillingDto>);

impl WorkspaceBillingState {
    pub fn new(dto: oarchat_protocol::billing::WorkspaceBillingDto) -> Self {
        Self(Arc::new(dto))
    }
}

impl From<oarchat_protocol::billing::WorkspaceBillingDto> for WorkspaceBillingState {
    fn from(dto: oarchat_protocol::billing::WorkspaceBillingDto) -> Self {
        Self::new(dto)
    }
}

impl std::ops::Deref for WorkspaceBillingState {
    type Target = oarchat_protocol::billing::WorkspaceBillingDto;
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl PartialEq for WorkspaceBillingState {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

compact_items! {
    impl PartialEq for CachedMarkdownEntry {
        #[inline]
        fn eq(&self, other: &Self) -> bool { Arc::ptr_eq(&self.content, &other.content) }
    }
    impl Eq for CachedMarkdownEntry {}
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
    pub enum MediaVariant { Thumbnail, Original }
    impl MediaVariant {
        #[inline]
        pub fn from_str_lossy(raw: &str) -> Self { if raw.eq_ignore_ascii_case("thumbnail") { Self::Thumbnail } else { Self::Original } }
        #[inline]
        pub const fn as_str(self) -> &'static str { match self { Self::Thumbnail => "thumbnail", Self::Original => "original" } }
    }
    #[inline]
    pub fn revoke_blob_url_if_needed(url: &str) {
        #[cfg(target_arch = "wasm32")]
        if url.starts_with("blob:") { let _ = web_sys::Url::revoke_object_url(url); }
        #[cfg(not(target_arch = "wasm32"))]
        let _ = url;
    }
    #[derive(Debug, Clone)]
    pub struct ByteBoundedLru<K: Eq + Hash + Clone, V: Clone> {
        map: HashMap<K, (V, u64, usize)>, order: VecDeque<(K, u64)>, tick: u64, total_bytes: usize, max_entries: usize, max_bytes: usize,
    }
    impl<K: Eq + Hash + Clone, V: Clone> ByteBoundedLru<K, V> {
        pub fn new(max_entries: usize, max_bytes: usize) -> Self {
            Self { map: HashMap::new(), order: VecDeque::new(), tick: 0, total_bytes: 0, max_entries: max_entries.max(1), max_bytes: max_bytes.max(1) }
        }
        pub fn len(&self) -> usize { self.map.len() }
        pub fn is_empty(&self) -> bool { self.map.is_empty() }
        pub fn total_bytes(&self) -> usize { self.total_bytes }
        pub fn max_entries(&self) -> usize { self.max_entries }
        pub fn contains_key<Q: Hash + Eq + ?Sized>(&self, key: &Q) -> bool where K: Borrow<Q> { self.map.contains_key(key) }
        pub fn get<Q: Hash + Eq + ?Sized>(&self, key: &Q) -> Option<&V> where K: Borrow<Q> { self.map.get(key).map(|(v, _, _)| v) }
        fn compact_order(&mut self) { self.order.retain(|(k, g)| self.map.get(k).is_some_and(|(_, cg, _)| *cg == *g)); }
        pub fn touch(&mut self, key: &K) -> Option<&V> {
            let (_, gen_slot, _) = self.map.get_mut(key)?;
            self.tick = self.tick.wrapping_add(1);
            *gen_slot = self.tick;
            self.order.push_back((key.clone(), self.tick));
            if self.order.len() > self.map.len().saturating_mul(4).max(64) { self.compact_order(); }
            self.map.get(key).map(|(v, _, _)| v)
        }
        pub fn insert_with_evict_kv<F: FnMut(&K, &V)>(&mut self, key: K, value: V, est_bytes: usize, mut on_evict: F) {
            self.tick = self.tick.wrapping_add(1);
            let bytes = est_bytes.max(1);
            if let Some((old_val, _, old_bytes)) = self.map.remove(&key) {
                self.total_bytes = self.total_bytes.saturating_sub(old_bytes);
                on_evict(&key, &old_val);
            }
            while !self.map.is_empty() && (self.map.len() >= self.max_entries || self.total_bytes.saturating_add(bytes) > self.max_bytes) {
                let Some((victim, vgen)) = self.order.pop_front() else { break };
                if self.map.get(&victim).is_some_and(|(_, cg, _)| *cg == vgen) && let Some((ev, _, eb)) = self.map.remove(&victim) {
                    self.total_bytes = self.total_bytes.saturating_sub(eb);
                    on_evict(&victim, &ev);
                }
            }
            self.total_bytes = self.total_bytes.saturating_add(bytes);
            self.map.insert(key.clone(), (value, self.tick, bytes));
            self.order.push_back((key, self.tick));
            if self.order.len() > self.map.len().saturating_mul(4).max(64) { self.compact_order(); }
        }
        pub fn insert_with_evict<F: FnMut(&V)>(&mut self, key: K, value: V, bytes: usize, mut f: F) { self.insert_with_evict_kv(key, value, bytes, |_, v| f(v)); }
        pub fn insert(&mut self, key: K, value: V, est_bytes: usize) { self.insert_with_evict_kv(key, value, est_bytes, |_, _| {}); }
        pub fn clear_with<F: FnMut(&V)>(&mut self, mut on_evict: F) {
            for (_, (v, _, _)) in self.map.drain() { on_evict(&v); }
            self.order.clear(); self.total_bytes = 0; self.tick = 0;
        }
        pub fn retain_with_kv<P: FnMut(&K, &V) -> bool, F: FnMut(&K, &V)>(&mut self, mut keep: P, mut on_evict: F) {
            let mut next_bytes = 0usize;
            self.map.retain(|k, (v, _, b)| if keep(k, v) { next_bytes = next_bytes.saturating_add(*b); true } else { on_evict(k, v); false });
            self.total_bytes = next_bytes;
            self.compact_order();
        }
        pub fn retain_with<P: FnMut(&K, &V) -> bool, F: FnMut(&V)>(&mut self, keep: P, mut f: F) { self.retain_with_kv(keep, |_, v| f(v)); }
        pub fn clear(&mut self) { self.clear_with(|_| {}); }
    }
    type WatcherEntry<T> = (Signal<T>, Owner, usize);
    type WatcherMap<K, T> = HashMap<K, WatcherEntry<T>>;
    fn watch_per_key<K: Eq + Hash + Clone + 'static, T: Clone + PartialEq + 'static>(watchers: Stored<WatcherMap<K, T>>, key: K, initial: T) -> T {
        let is_live = Owner::current().is_live();
        let sig = watchers.with(|map| {
            if let Some((sig, _, refs)) = map.get_mut(&key) {
                if is_live { *refs = refs.saturating_add(1); }
                *sig
            } else {
                let (owner, sig) = create_root(|| signal(initial));
                map.insert(key.clone(), (sig, owner, usize::from(is_live)));
                sig
            }
        });
        if is_live {
            cleanup(move || watchers.with(|map| { if let Some((_, _, refs)) = map.get_mut(&key) { *refs = refs.saturating_sub(1); } }));
        }
        sig.get()
    }
    pub struct PerKeyLru<K: Eq + Hash + Clone + 'static, V: Clone + PartialEq + 'static> {
        lru: Stored<ByteBoundedLru<K, V>>, watchers: Stored<WatcherMap<K, Option<V>>>,
    }
    impl<K: Eq + Hash + Clone + 'static, V: Clone + PartialEq + 'static> Clone for PerKeyLru<K, V> { fn clone(&self) -> Self { *self } }
    impl<K: Eq + Hash + Clone + 'static, V: Clone + PartialEq + 'static> Copy for PerKeyLru<K, V> {}
    impl<K: Eq + Hash + Clone + 'static, V: Clone + PartialEq + 'static> PerKeyLru<K, V> {
        pub fn new(max_entries: usize, max_bytes: usize) -> Self { Self::from_lru(ByteBoundedLru::new(max_entries, max_bytes)) }
        pub fn from_lru(lru: ByteBoundedLru<K, V>) -> Self { Self { lru: stored(lru), watchers: stored(HashMap::new()) } }
        pub fn len(self) -> usize { self.lru.with(|c| c.len()) }
        pub fn is_empty(self) -> bool { self.len() == 0 }
        pub fn total_bytes(self) -> usize { self.lru.with(|c| c.total_bytes()) }
        pub fn contains_key(self, key: &K) -> bool { self.lru.with(|c| c.contains_key(key)) }
        pub fn contains_key_untracked(self, key: &K) -> bool { self.contains_key(key) }
        pub fn get_untracked(self, key: &K) -> Option<V> { self.lru.with(|c| c.touch(key).cloned()) }
        pub fn watch(self, key: K) -> Option<V> { let init = self.lru.with(|c| c.touch(&key).cloned()); watch_per_key(self.watchers, key, init) }
        fn flush_watchers(self, evicted: &[K], updates: Vec<(K, V)>, prune_limit: usize) {
            let up_keys: HashSet<K> = updates.iter().map(|(k, _)| k.clone()).collect();
            let (mut to_clear, mut to_set, mut dead) = (Vec::new(), Vec::new(), Vec::new());
            self.watchers.with(|map| {
                for ek in evicted {
                    if !up_keys.contains(ek) && let Some((sig, _, refs)) = map.get(ek) {
                        if *refs > 0 { to_clear.push(*sig); } else if let Some((_, owner, _)) = map.remove(ek) { dead.push(owner); }
                    }
                }
                for (k, v) in updates { if let Some((sig, _, _)) = map.get(&k) { to_set.push((*sig, v)); } }
                if map.len() > prune_limit {
                    map.retain(|k, (_, owner, refs)| if *refs == 0 && !up_keys.contains(k) { dead.push(*owner); false } else { true });
                }
            });
            for owner in dead { owner.dispose(); }
            if !to_clear.is_empty() || !to_set.is_empty() {
                batch(|| { for sig in to_clear { sig.set(None); } for (sig, val) in to_set { sig.set(Some(val)); } });
            }
        }
        pub fn insert_with_evict<F: FnMut(&V)>(self, key: K, value: V, backing_bytes: usize, mut on_evict: F) {
            let mut evicted = Vec::new();
            let limit = self.lru.with(|cache| {
                cache.insert_with_evict_kv(key.clone(), value.clone(), backing_bytes, |ek, ev| {
                    on_evict(ev);
                    if ek != &key { evicted.push(ek.clone()); }
                });
                cache.max_entries().saturating_mul(2).max(128)
            });
            self.flush_watchers(&evicted, vec![(key, value)], limit);
        }
        pub fn insert(self, key: K, value: V, backing_bytes: usize) { self.insert_with_evict(key, value, backing_bytes, |_| {}); }
        pub fn insert_batch(self, entries: Vec<(K, V, usize)>) {
            if entries.is_empty() { return; }
            let (mut evicted, mut inserted) = (Vec::new(), Vec::with_capacity(entries.len()));
            let limit = self.lru.with(|cache| {
                for (k, v, b) in entries {
                    cache.insert_with_evict_kv(k.clone(), v.clone(), b, |ek, _| { if ek != &k { evicted.push(ek.clone()); } });
                    inserted.push((k, v));
                }
                cache.max_entries().saturating_mul(2).max(128)
            });
            self.flush_watchers(&evicted, inserted, limit);
        }
        pub fn retain_with<P: FnMut(&K, &V) -> bool, F: FnMut(&V)>(self, keep: P, mut on_evict: F) {
            let mut evicted = Vec::new();
            self.lru.with(|cache| cache.retain_with_kv(keep, |k, v| { on_evict(v); evicted.push(k.clone()); }));
            self.flush_watchers(&evicted, Vec::new(), 0);
        }
        pub fn clear_with<F: FnMut(&V)>(self, on_evict: F) {
            self.lru.with(|cache| cache.clear_with(on_evict));
            let (mut to_clear, mut dead) = (Vec::new(), Vec::new());
            self.watchers.with(|map| map.retain(|_, (sig, owner, refs)| if *refs > 0 { to_clear.push(*sig); true } else { dead.push(*owner); false }));
            for owner in dead { owner.dispose(); }
            if !to_clear.is_empty() { batch(|| { for sig in to_clear { sig.set(None); } }); }
        }
        pub fn clear(self) { self.clear_with(|_| {}); }
    }
    #[derive(Debug, Clone)]
    pub struct FifoSet<T: Eq + Hash + Clone> { map: HashMap<T, u64>, order: VecDeque<(T, u64)>, tick: u64, cap: usize }
    impl<T: Eq + Hash + Clone> FifoSet<T> {
        pub fn new(cap: usize) -> Self { Self { map: HashMap::new(), order: VecDeque::new(), tick: 0, cap: cap.max(1) } }
        pub fn len(&self) -> usize { self.map.len() }
        pub fn is_empty(&self) -> bool { self.map.is_empty() }
        pub fn contains<Q: Hash + Eq + ?Sized>(&self, key: &Q) -> bool where T: Borrow<Q> { self.map.contains_key(key) }
        pub fn insert(&mut self, key: T) -> bool {
            if self.map.contains_key(&key) { return false; }
            self.tick = self.tick.wrapping_add(1);
            self.map.insert(key.clone(), self.tick);
            self.order.push_back((key, self.tick));
            while self.map.len() > self.cap {
                let Some((old, gid)) = self.order.pop_front() else { break };
                if self.map.get(&old).copied() == Some(gid) { self.map.remove(&old); }
            }
            if self.order.len() > self.cap.saturating_mul(4).max(64) { self.order.retain(|(k, g)| self.map.get(k).copied() == Some(*g)); }
            true
        }
        pub fn remove<Q: Hash + Eq + ?Sized>(&mut self, key: &Q) -> bool where T: Borrow<Q> { self.map.remove(key).is_some() }
        pub fn clear(&mut self) { self.map.clear(); self.order.clear(); self.tick = 0; }
    }
    #[derive(Debug, Clone)]
    pub struct TtlKeySet<T: Eq + Hash + Clone> { map: HashMap<T, DateTime<Utc>>, cap: usize }
    impl<T: Eq + Hash + Clone> TtlKeySet<T> {
        pub fn new(cap: usize) -> Self { Self { map: HashMap::new(), cap: cap.max(1) } }
        pub fn len(&self) -> usize { self.map.len() }
        pub fn is_empty(&self) -> bool { self.map.is_empty() }
        pub fn is_active(&mut self, key: &T, now: DateTime<Utc>) -> bool {
            match self.map.get(key) {
                Some(&exp) if exp > now => true,
                Some(_) => { self.map.remove(key); false }
                None => false,
            }
        }
        pub fn insert_ttl(&mut self, key: T, ttl_secs: i64, now: DateTime<Utc>) {
            let exp = now + chrono::Duration::seconds(ttl_secs.max(1));
            if !self.map.contains_key(&key) && self.map.len() >= self.cap {
                self.map.retain(|_, e| *e > now);
                if self.map.len() >= self.cap
                    && let Some(old) = self.map.iter().min_by_key(|(_, e)| **e).map(|(k, _)| k.clone())
                {
                    self.map.remove(&old);
                }
            }
            self.map.insert(key, exp);
        }
        pub fn remove(&mut self, key: &T) -> bool { self.map.remove(key).is_some() }
        pub fn clear(&mut self) { self.map.clear(); }
    }
    impl LinkPreviewItem {
        pub fn is_empty_fallback(&self) -> bool {
            self.title.trim().is_empty()
                && self.description.trim().is_empty()
                && self.image_url.as_deref().is_none_or(str::is_empty)
        }
    }
    impl MemberIndex {
        pub fn from_members(members: &[MemberItem]) -> Self {
            let (mut id_map, mut name_map) = (HashMap::with_capacity(members.len()), HashMap::with_capacity(members.len()));
            for m in members {
                let arc = Arc::new(m.clone());
                id_map.insert(m.id, Arc::clone(&arc));
                let t = m.display_name.trim();
                if !t.is_empty() { name_map.entry(t.to_string()).or_insert(arc); }
            }
            Self { id_map, name_map }
        }
        pub fn by_id(&self, id: Uuid) -> Option<&Arc<MemberItem>> { self.id_map.get(&id) }
        pub fn by_name(&self, name: &str) -> Option<&Arc<MemberItem>> { let t = name.trim(); (!t.is_empty()).then(|| self.name_map.get(t)).flatten() }
        pub fn resolve(&self, sender_id: Option<Uuid>, sender_name: &str) -> Option<&Arc<MemberItem>> {
            sender_id.and_then(|id| self.id_map.get(&id)).or_else(|| self.by_name(sender_name))
        }
    }
    impl MentionNameIndex {
        pub fn build(members: &[MemberItem], current_user_name: &str) -> Self {
            let (mut seen, mut sorted) = (HashSet::with_capacity(members.len() * 2), Vec::with_capacity(members.len() * 2));
            let is_reserved_broadcast = |s: &str| {
                s.eq_ignore_ascii_case("all") || s.eq_ignore_ascii_case("everyone") || s == "所有人"
            };
            // Pass 1: Insert every member's canonical raw display name first so crafted
            // names (e.g. `$Alice`, `<Alice>`, zero-width chars) can never shadow a real
            // member's exact display name via a derived variant.
            for m in members {
                let n = m.display_name.trim();
                if n.is_empty() || is_reserved_broadcast(n) {
                    continue;
                }
                if seen.insert(n.to_lowercase()) {
                    sorted.push((n.chars().count(), n.to_string(), m.id));
                }
            }
            // Pass 2: Also index escaped, sanitized, and WYSIWYG mention variants only when
            // they do not collide with any canonical display name or earlier variant
            // (X-6231267110 / F-e1e83199c4).
            for m in members {
                let n = m.display_name.trim();
                if n.is_empty() || is_reserved_broadcast(n) {
                    continue;
                }
                for tok in crate::composer::mention_token_variants(n) {
                    if let Some(variant) = tok.strip_prefix('@').map(str::trim)
                        && !variant.is_empty()
                        && !is_reserved_broadcast(variant)
                        && seen.insert(variant.to_lowercase())
                    {
                        sorted.push((variant.chars().count(), variant.to_string(), m.id));
                    }
                }
            }
            sorted.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
            let sorted_members: Vec<(String, Uuid)> = sorted.into_iter().map(|(_, n, id)| (n, id)).collect();
            let mut by_first_char: HashMap<char, Vec<usize>> = HashMap::new();
            for (idx, (name, _)) in sorted_members.iter().enumerate() {
                if let Some(ch) = name.chars().next() { by_first_char.entry(ch.to_lowercase().next().unwrap_or(ch)).or_default().push(idx); }
            }
            Self { current_user_name: current_user_name.trim().to_string(), sorted_members, by_first_char }
        }
        pub fn match_prefix(&self, rest: &str) -> Option<(&str, Uuid)> {
            let first = rest.chars().next()?;
            for &idx in self.by_first_char.get(&first.to_lowercase().next().unwrap_or(first))? {
                let (name, uid) = &self.sorted_members[idx];
                if rest.len() >= name.len() && rest.is_char_boundary(name.len()) && rest[..name.len()].eq_ignore_ascii_case(name) {
                    return Some((name.as_str(), *uid));
                }
            }
            None
        }
        pub fn display_names_vec(&self) -> Vec<String> { self.sorted_members.iter().map(|(n, _)| n.clone()).collect() }
    }
    impl Default for ActiveChannelMeta {
        fn default() -> Self {
            Self { id: Uuid::nil(), name: String::new(), topic: String::new(), kind: String::new(), is_default: false, can_manage: false, pinned_count: 0, notify_level: "inherit".into() }
        }
    }
    impl ViewportFlags {
        pub fn from_profile(p: &ViewportProfile) -> Self {
            Self::from_profile_and_fold(p, 0.0, oarchat_ui::FoldGeometry::default())
        }
        pub fn from_profile_and_fold(
            p: &ViewportProfile,
            height: f32,
            fold: oarchat_ui::FoldGeometry,
        ) -> Self {
            let size_class = p.size_class_with_fold(height, fold);
            let is_compact_shell = size_class == oarchat_ui::ShellSizeClass::Compact;
            let is_medium_shell = size_class == oarchat_ui::ShellSizeClass::Medium;
            let is_expanded_shell = size_class == oarchat_ui::ShellSizeClass::Expanded;
            let is_pad_shell = p.is_touch && !is_compact_shell;
            let fold_kind = fold.kind();
            let is_foldable_dual_pane = p.is_foldable_dual_pane(height, fold);
            let duo_vertical_bar = if is_compact_shell {
                p.duo_vertical_bar_side_with_height(height)
            } else {
                oarchat_ui::VerticalBarSide::None
            };
            let desktop_docked_medium = !p.is_touch
                && is_medium_shell
                && p.width >= oarchat_ui::K_DESKTOP_SIDEBAR_DRAWER_BREAKPOINT;
            let sidebar_as_drawer = is_medium_shell
                && !is_foldable_dual_pane
                && !desktop_docked_medium
                && fold_kind != oarchat_ui::FoldPostureKind::BookVertical;
            Self {
                size_class,
                is_compact_shell,
                is_medium_shell,
                is_expanded_shell,
                is_pad_shell,
                is_foldable_dual_pane,
                fold_kind,
                duo_vertical_bar,
                is_compact_overlay: p.width < oarchat_ui::K_COMPACT_OVERLAY_BREAKPOINT
                    || (p.is_touch && is_compact_shell),
                is_touch: p.is_touch,
                is_touch_or_compact: p.is_touch || is_compact_shell,
                sidebar_as_drawer,
                right_panel_as_overlay: is_medium_shell,
                tuck_sidebar_for_right: is_expanded_shell
                    && p.width < oarchat_ui::K_THREE_PANE_BREAKPOINT,
                allow_compact_density: !p.is_touch && p.width >= 720.0,
                is_narrow_header: p.width < 980.0,
                is_mobile_compact_avatars: p.width < 360.0,
                win_trailing_controls: !is_compact_shell && p.chrome.controls_side == oarchat_ui::WindowControlsSide::Trailing,
                text_scale_pct: (p.text_scale * 100.0).round() as i32,
            }
        }
    }
    impl EndpointRegion {
        pub fn base_url(self) -> &'static str {
            match self {
                Self::LocalDev => "http://127.0.0.1:8091",
                Self::Global => "https://api.oarchat.com",
                Self::ChinaMainland => option_env!("OARCHAT_API_CN_BASE_URL")
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or("https://api.oarchat.com"),
            }
        }
    }
    impl WorkspaceItem {
        pub(crate) fn new_member(id: Uuid, name: String, slug: String) -> Self { Self { id, name, slug, role: "member".into(), plan: "Team".into(), member_count: 1 } }
    }
    impl ChannelItem {
        pub(crate) fn new_basic(id: Uuid, name: impl Into<String>, topic: impl Into<String>, kind: &str) -> Self {
            Self {
                id,
                name: name.into(),
                topic: topic.into(),
                kind: kind.into(),
                is_default: false,
                can_manage: false,
                unread_count: 0,
                mention_count: 0,
                pinned_count: 0,
                last_seq: 0,
                last_read_seq: 0,
                notify_level: "inherit".into(),
                last_message_at: None,
                last_message_preview: None,
                participants: Vec::new(),
                cleared_before_seq: 0,
                is_group_dm: false,
            }
        }
        pub fn is_direct(&self) -> bool {
            self.kind == "dm" || self.kind == "direct"
        }
        pub fn is_group_direct(&self) -> bool {
            self.is_direct() && (self.is_group_dm || self.participants.len() >= 3)
        }
    }
    impl AttachmentItem {
        pub fn natural_aspect_ratio(&self) -> Option<f32> {
            if let (Some(w), Some(h)) = (self.width, self.height)
                && w > 0
                && h > 0
            {
                return Some(w as f32 / h as f32);
            }
            self.thumbhash
                .as_deref()
                .and_then(crate::media::thumbhash_aspect_ratio)
        }
        pub fn is_long_image(&self) -> bool {
            if let (Some(w), Some(h)) = (self.width, self.height)
                && w > 0
                && h > 0
            {
                return (w as f32 / h as f32) < 0.35;
            }
            false
        }
    }
    impl MessageQuoteItem {
        pub fn from_message(msg: &ChatMessageItem) -> Self {
            let compact = msg.body.split_whitespace().collect::<Vec<_>>().join(" ");
            let mut chars = compact.chars();
            let preview: String = chars.by_ref().take(160).collect();
            let text = if chars.next().is_some() {
                format!("{preview}…")
            } else {
                preview
            };
            Self {
                message_id: msg.id,
                sender_id: msg.sender_id,
                sender_name: msg.sender_name.clone(),
                text,
                attachment_count: msg.attachments.len() as u32,
            }
        }
    }
    impl ChatMessageItem {
        pub(crate) fn new_base(id: Uuid, channel_id: Uuid, sender_id: Option<Uuid>, sender_name: impl Into<String>, body: impl Into<String>, created_at: DateTime<Utc>, date_group: impl Into<String>) -> Self {
            Self {
                id, client_key: None, seq: 0, channel_id, parent_id: None, sender_id, sender_name: sender_name.into(), sender_title: None,
                sender_avatar_url: None, is_webhook: false, reply_to: None, body: body.into(), created_at, date_group: date_group.into(),
                edited: false, edited_at: None, pinned: false, saved: false, pending_outbox: false, reply_count: 0, reactions: Vec::new(), attachments: Vec::new(),
            }
        }
        #[inline]
        pub fn stable_key(&self) -> Uuid { self.client_key.unwrap_or(self.id) }
    }
    impl MemberItem {
        pub fn active_status(&self) -> Option<(String, String)> {
            if self.status_expires_at.is_some_and(|exp| exp <= Utc::now()) { return None; }
            let (emoji, text) = (self.status_emoji.as_deref().unwrap_or("").trim(), self.status_text.as_deref().unwrap_or("").trim());
            (!emoji.is_empty() || !text.is_empty()).then(|| (emoji.to_string(), text.to_string()))
        }
    }
    impl DeviceSessionItem {
        pub fn display_title(&self, unknown_label: &str) -> String {
            let name = self.device_name.trim();
            if !name.is_empty() { return name.to_string(); }
            match self.platform.trim().to_ascii_lowercase().as_str() {
                "macos" => "macOS".into(),
                "ios" => "iOS".into(),
                "android" => "Android".into(),
                "windows" => "Windows".into(),
                "linux" => "Linux".into(),
                "web" => "Web".into(),
                _ => unknown_label.to_string(),
            }
        }
    }
    pub fn split_custom_status(raw: &str) -> Option<(String, String)> {
        let trimmed = raw.trim();
        let first = trimmed.chars().next()?;
        let is_emoji_token = |s: &str| {
            let cnt = s.chars().count();
            cnt > 0
                && cnt <= 16
                && !s.chars().any(|c| c.is_alphabetic() || c.is_numeric() || c.is_ascii_punctuation())
        };
        if !first.is_alphabetic() && !first.is_numeric() && !first.is_ascii_punctuation() {
            if let Some(idx) = trimmed.find(char::is_whitespace) {
                let lead = trimmed[..idx].trim();
                if is_emoji_token(lead) {
                    return Some((lead.into(), trimmed[idx..].trim().into()));
                }
            } else if is_emoji_token(trimmed) {
                return Some((trimmed.into(), String::new()));
            }
        }
        Some((String::new(), trimmed.into()))
    }
    pub fn parse_member_status_json(val: Option<&serde_json::Value>) -> (Option<String>, Option<String>, Option<DateTime<Utc>>) {
        let Some(obj) = val.and_then(|v| v.as_object()) else { return (None, None, None) };
        let gs = |k| obj.get(k).and_then(|v| v.as_str()).map(str::trim).filter(|s| !s.is_empty()).map(str::to_string);
        let (emoji, text) = (gs("emoji"), gs("text"));
        if emoji.is_none() && text.is_none() { return (None, None, None); }
        let exp = obj.get("expires_at").and_then(|v| v.as_str()).and_then(|s| DateTime::parse_from_rfc3339(s).ok()).map(|dt| dt.with_timezone(&Utc));
        (emoji, text, exp)
    }
    impl WorkspaceInviteItem {
        #[allow(clippy::too_many_arguments)]
        pub(crate) fn from_parts(id: String, code: String, role: String, invite_url: String, used_count: u32, max_uses: Option<u32>, exp: DateTime<Utc>, active: bool, locale: Locale) -> Self {
            Self {
                id, code, role, invite_url, used_count, max_uses,
                expires_at: format_local_short_datetime(locale, exp), expires_at_dt: Some(exp), active,
                target_email: None, note: None, creator_name: None,
            }
        }
        pub(crate) fn from_dto(inv: oarchat_protocol::models::WorkspaceInviteDto, locale: Locale) -> Self {
            let code = inv.code.unwrap_or_default();
            let invite_url = inv.invite_url.filter(|s| !s.is_empty()).unwrap_or_else(|| {
                if code.is_empty() { String::new() } else { format!("https://oarchat.com/invite/#code={code}") }
            });
            Self {
                id: inv.id.to_string(),
                code,
                role: inv.role,
                invite_url,
                used_count: inv.used_count.max(0) as u32,
                max_uses: (inv.max_uses > 0).then_some(inv.max_uses as u32),
                expires_at: format_local_short_datetime(locale, inv.expires_at),
                expires_at_dt: Some(inv.expires_at),
                active: inv.revoked_at.is_none(),
                target_email: inv.target_email.filter(|s| !s.trim().is_empty()),
                note: inv.note.filter(|s| !s.trim().is_empty()),
                creator_name: inv.creator_name.filter(|s| !s.trim().is_empty()),
            }
        }
        pub fn is_email_invite(&self) -> bool {
            self.target_email.as_deref().is_some_and(|e| !e.trim().is_empty())
        }
        pub fn is_link_invite(&self) -> bool {
            !self.is_email_invite()
        }
        pub fn has_code(&self) -> bool {
            !self.code.trim().is_empty()
        }
        pub fn is_revoked(&self) -> bool {
            !self.active
        }
        pub fn is_expired(&self) -> bool {
            self.expires_at_dt.is_some_and(|exp| exp <= Utc::now())
        }
        pub fn is_exhausted(&self) -> bool {
            self.max_uses.is_some_and(|max| max > 0 && self.used_count >= max)
        }
        pub fn is_valid_now(&self) -> bool {
            self.active && !self.is_expired() && !self.is_exhausted()
        }
    }
    impl ChannelCategoryItem {
        pub fn is_default_channels(&self) -> bool { self.kind == "channels" }
        pub fn is_direct(&self) -> bool { self.kind == "direct" }
        pub fn is_custom(&self) -> bool { self.kind == "custom" }
        pub fn display_name(&self, store: ClientStore) -> String {
            if self.kind == "channels" && self.name_is_default { store.tr("sectionChannels") }
            else if self.kind == "direct" && self.name_is_default { store.tr("directMessages") }
            else { self.name.clone() }
        }
    }
    impl SidebarDropTarget {
        pub fn source(&self) -> SidebarDragPayload {
            match *self { Self::ChannelRow { source, .. } | Self::DirectRow { source, .. } | Self::CategoryBucket { source, .. } | Self::CategoryEdge { source, .. } => source }
        }
    }
    #[derive(Default)]
    struct FixtureSeed {
        ws_id: Uuid, ch_design: Uuid, me_id: Uuid, workspaces: Vec<WorkspaceItem>, channels: Vec<ChannelItem>,
        members: Vec<MemberItem>, messages: Vec<ChatMessageItem>, audit_logs: Vec<AuditLogItem>,
        workspace_files: Vec<WorkspaceFileItem>, workspace_invites: Vec<WorkspaceInviteItem>,
        active_sessions: Vec<DeviceSessionItem>, saved_items: Vec<ChatMessageItem>,
        later_items: Vec<ChatMessageItem>, pinned_items: Vec<ChatMessageItem>,
        mentions_list: Vec<ChatMessageItem>, threads_list: Vec<ChatMessageItem>,
        later_ids: HashSet<Uuid>, saved_ids: HashSet<Uuid>,
    }
    struct StoreInit {
        live_mode: bool, base_url: String, initial_locale_pref: LocalePreference, initial_locale: Locale, initial_theme: ThemePreference,
        initial_density: MessageDensity,
        initial_auth: AuthStage, initial_settings_open: bool, initial_mobile_chat: bool, seed: FixtureSeed,
        viewport_sig: Signal<ViewportProfile>, viewport_height_sig: Signal<f32>,
        fold_geometry_sig: Signal<oarchat_ui::FoldGeometry>, focus_mode_sig: Signal<FocusModeState>,
        thread_unread_counts_sig: Signal<HashMap<Uuid, u32>>, external_channel_unread_counts_sig: Signal<HashMap<Uuid, ExternalChannelUnread>>, overlay_sig: Signal<Option<ActiveOverlay>>,
        mentions_list_sig: Signal<Vec<ChatMessageItem>>, mentions_meta_sig: Signal<HashMap<Uuid, MentionMeta>>,
        threads_list_sig: Signal<Vec<ChatMessageItem>>, threads_meta_sig: Signal<HashMap<Uuid, ThreadSummaryMeta>>,
        followed_thread_ids_sig: Signal<HashSet<Uuid>>,
        channels_sig: Signal<Vec<ChannelItem>>, active_channel_id_sig: Signal<Uuid>,
        messages_sig: Signal<Vec<ChatMessageItem>>, online_user_ids_sig: Signal<HashSet<Uuid>>,
        members_sig: Signal<Vec<MemberItem>>, current_user_name_sig: Signal<String>,
        meeting_cards_sig: Signal<HashMap<Uuid, oarchat_protocol::models::MeetingCardDto>>,
        notebook_cards_sig: Signal<HashMap<Uuid, oarchat_protocol::notebook::NotebookCardDto>>,
        structured_cards_sig: Signal<HashMap<Uuid, oarchat_protocol::StructuredCardDto>>,
        email_metas_sig: Signal<HashMap<Uuid, oarchat_protocol::EmailMessageMetaDto>>,
        notebook: crate::notebook_state::NotebookClientState,
        analytics_cards_sig: Signal<HashMap<Uuid, oarchat_protocol::AnalyticsCardDto>>,
        analytics: crate::analytics_state::AnalyticsClientState,
        monitor_cards_sig: Signal<HashMap<Uuid, oarchat_protocol::MonitorCardDto>>,
        monitor: crate::monitor_state::MonitorClientState,
        issue_cards_sig: Signal<HashMap<Uuid, oarchat_protocol::IssueCardDto>>,
        issues: crate::issues_state::IssuesClientState,
        initial_md_cache: ByteBoundedLru<(u64, u64), CachedMarkdownEntry>,
        active_channel_messages_memo: Memo<Arc<Vec<ChatMessageItem>>>, member_index_memo: Memo<Arc<MemberIndex>>,
        mention_names_memo: Memo<Arc<MentionNameIndex>>, active_channel_meta_memo: Memo<Option<ActiveChannelMeta>>,
        channel_unread_map_memo: Memo<Arc<HashMap<Uuid, (u32, u32)>>>, unread_summary_memo: Memo<UnreadSummary>,
        viewport_flags_memo: Memo<ViewportFlags>,
        viewport_chrome_memo: Memo<oarchat_ui::WindowChromeInsets>,
        reduce_motion_memo: Memo<bool>,
        has_any_meeting_cards_memo: Memo<bool>,
        has_any_notebook_cards_memo: Memo<bool>,
        has_any_structured_cards_memo: Memo<bool>,
        has_any_email_metas_memo: Memo<bool>,
        has_any_analytics_cards_memo: Memo<bool>,
        has_any_monitor_cards_memo: Memo<bool>,
        has_any_issue_cards_memo: Memo<bool>,
    }
}

macro_rules! demo_items {
    (@ch $( ($id:expr, $name:literal, $topic:literal, $kind:literal, $def:literal, $mgr:literal, $unr:literal, $men:literal, $pin:literal, $seq:literal, $rseq:literal, $nl:literal) );+ $(;)?) => {
        vec![ $( ChannelItem {
            is_default: $def, can_manage: $mgr, unread_count: $unr, mention_count: $men, pinned_count: $pin,
            last_seq: $seq, last_read_seq: $rseq, notify_level: $nl.into(),
            ..ChannelItem::new_basic($id, $name, $topic, $kind)
        } ),+ ]
    };
    (@msg $ch:expr, $now:expr; $( ($id:expr, $seq:literal, $par:expr, $uid:expr, $name:literal, $title:literal, $av:literal, $pin:literal, $sav:literal, $rc:literal, $rx:expr, $body:literal) );+ $(;)?) => {
        vec![ $( ChatMessageItem {
            seq: $seq, parent_id: $par, sender_title: Some($title.into()), sender_avatar_url: Some($av.into()),
            pinned: $pin, saved: $sav, reply_count: $rc, reactions: $rx,
            ..ChatMessageItem::new_base($id, $ch, Some($uid), $name, $body, $now, "今天")
        } ),+ ]
    };
    (@mem $loc:expr; $( ($id:expr, $name:literal, $email:literal, $role:literal, $title:literal, $st:expr, $av:literal, $dt:expr) );+ $(;)?) => {
        vec![ $( {
            let (st, dt): (Option<(&str, &str)>, Option<DateTime<Utc>>) = ($st, $dt);
            MemberItem {
                id: $id, display_name: $name.into(), email: $email.into(), role: $role.into(), title: $title.into(),
                status_emoji: st.map(|(e, _)| e.into()), status_text: st.map(|(_, t)| t.into()), status_expires_at: None,
                avatar_url: Some($av.into()), online: dt.is_some(),
                last_active: dt.map_or_else(|| "—".into(), |t| format_local_short_datetime($loc, t)),
                last_active_at: dt, deactivated: false,
            }
        } ),+ ]
    };
    (@aud $loc:expr; $( ($id:literal, $actor_id:expr, $actor:literal, $av:expr, $code:literal, $cat:literal, $ttype:literal, $tid:literal, $target:literal, $dt:expr, $ip:literal, $detail:literal, $meta:literal) );+ $(;)?) => {
        vec![ $( {
            let dt = $dt;
            let raw_payload = serde_json::json!({
                "id": $id,
                "created_at": dt.to_rfc3339(),
                "actor_name": $actor,
                "action": $code,
                "target_type": $ttype,
                "target_id": $tid,
                "ip": $ip,
                "meta": serde_json::from_str::<serde_json::Value>($meta).unwrap_or_else(|_| serde_json::json!({})),
            });
            AuditLogItem {
                id: $id.into(), actor_id: $actor_id, actor: $actor.into(),
                actor_avatar_url: $av.map(str::to_string),
                verb_key: live_api::audit_action_label($loc, $code),
                target: $target.into(), target_type: $ttype.into(), target_id: $tid.into(),
                timestamp: format_local_short_datetime($loc, dt), date_group: format_local_date($loc, dt),
                created_at_dt: Some(dt), category: $cat.into(), event_code: $code.into(),
                ip: $ip.into(), detail: $detail.into(), meta_json: $meta.into(),
                raw_json: serde_json::to_string_pretty(&raw_payload).unwrap_or_else(|_| $meta.into()),
            }
        } ),+ ]
    };
}

compact_items! {
    impl FixtureSeed {
        fn demo(locale: Locale) -> Self {
            let [ws_id, ch_design, ch_fe, ch_growth, ch_dm_lin, msg1_id, msg2_id, msg3_id, r1, r2, r3, mem_su, mem_lin, mem_chen] =
                std::array::from_fn(|_| Uuid::new_v4());
            let now = Utc::now();
            let mut channels = demo_items! { @ch
                (ch_design, "产品设计", "设计系统 · 组件库 · 体验走查", "public", true, true, 0, 0, 1, 3, 3, "inherit");
                (ch_fe, "前端开发", "Quiet Precision v5.0 · 100% Pure Rust NSH", "public", false, true, 5, 1, 2, 12, 7, "inherit");
                (ch_growth, "增长与运营", "官网与双栈发布节奏", "public", false, true, 0, 0, 0, 4, 4, "mentions");
                (ch_dm_lin, "林一", "Direct message", "dm", false, false, 0, 0, 0, 2, 2, "inherit");
            };
            if let Some(dm) = channels.iter_mut().find(|c| c.id == ch_dm_lin) {
                dm.last_message_at = Some(now - chrono::Duration::minutes(12));
                dm.last_message_preview = Some(ChannelLastMessagePreviewItem {
                    seq: 2,
                    sender_id: Some(mem_lin),
                    sender_name: "林一".into(),
                    text: "今天下午一起过一下 Quiet Precision v5.0 全端走查清单。".into(),
                    attachment_kind: None,
                    attachment_count: 0,
                });
                dm.participants = vec![
                    ChannelParticipantItem {
                        id: mem_su,
                        display_name: "苏眠".into(),
                        online: true,
                        avatar_url: Some("bundled:su".into()),
                        title: Some("Design System".into()),
                        status_emoji: None,
                        status_text: None,
                        status_expires_at: None,
                    },
                    ChannelParticipantItem {
                        id: mem_lin,
                        display_name: "林一".into(),
                        online: true,
                        avatar_url: Some("bundled:lin".into()),
                        title: Some("设计负责人".into()),
                        status_emoji: Some("🎯".into()),
                        status_text: Some("设计走查中".into()),
                        status_expires_at: None,
                    },
                ];
            }
            let messages = demo_items! { @msg ch_design, now;
                (msg1_id, 1, None, mem_lin, "林一", "设计负责人", "bundled:lin", true, false, 3, vec![ReactionItem { emoji: "👍".into(), count: 2, mine: true }], "早上好 ☀️ **设计规范 v1.2** 整理完了，核心 token 全部收敛到 `4pt` 栅格。");
                (msg2_id, 2, None, mem_su, "苏眠", "Design System", "bundled:su", false, true, 0, Vec::new(), "收到。我把 tokens.json 导出了，字段和 NSH 的 `TidePalette` 一一对应。");
                (msg3_id, 3, None, mem_chen, "陈可", "Rust Engine", "bundled:chen", false, false, 0, vec![ReactionItem { emoji: "👀".into(), count: 1, mine: false }], "```rust\nlet palette = TidePalette::light();\nassert_eq!(palette.accent.r, 0x2B);\n```\n@苏眠 这样取 token 对吗？");
                (r1, 4, Some(msg1_id), mem_su, "苏眠", "Design System", "bundled:su", false, false, 0, Vec::new(), "收到，所有圆角和 1px 光学分割线都已同步。");
                (r2, 5, Some(msg1_id), mem_chen, "陈可", "Rust Engine", "bundled:chen", false, false, 0, Vec::new(), "桌面和移动端代码复用率已经达到 93%+，暗黑模式对比度 14.1:1 AAA。");
                (r3, 6, Some(msg1_id), mem_lin, "林一", "设计负责人", "bundled:lin", false, false, 0, Vec::new(), "完美，今天下午一起走查全端截图。");
            };
            let members = demo_items! { @mem locale;
                (mem_su, "苏眠", "demo@oarchat.com", "owner", "Design System", None, "bundled:su", Some(now));
                (mem_lin, "林一", "lin@oarchat.com", "admin", "设计负责人", Some(("🎯", "设计走查中")), "bundled:lin", Some(now - chrono::Duration::minutes(20)));
                (mem_chen, "陈可", "chen@oarchat.com", "member", "Rust Engine", None, "bundled:chen", None);
            };
            let audit_logs = demo_items! { @aud locale;
                ("1003", Some(mem_su), "苏眠", Some("bundled:su"), "workspace.invite_created", "members", "invite", "F5D2PUGT", "F5D2PUGT", now - chrono::Duration::minutes(5), "127.0.0.1", "F5D2PUGT · member", r#"{"code":"F5D2PUGT","role":"member"}"#);
                ("1002", Some(mem_su), "苏眠", Some("bundled:su"), "workspace.role_changed", "members", "user", "lin-yi", "林一", now - chrono::Duration::minutes(18), "203.0.113.42", "member → admin", r#"{"display_name":"林一","from_role":"member","to_role":"admin"}"#);
                ("1001", Some(mem_lin), "林一", Some("bundled:lin"), "channel.created", "channels", "channel", "design", "#design", now - chrono::Duration::hours(26), "127.0.0.1", "public · #design", r#"{"name":"design","is_private":false}"#);
            };
            Self {
                ws_id, ch_design, me_id: mem_su,
                workspaces: vec![WorkspaceItem { id: ws_id, name: "Acme Studio".into(), slug: "acme-studio".into(), role: "owner".into(), plan: "Cloud Team".into(), member_count: 12 }],
                channels, members,
                saved_items: vec![messages[1].clone()], later_items: vec![messages[0].clone()],
                pinned_items: vec![messages[0].clone()], mentions_list: vec![messages[2].clone()],
                threads_list: vec![messages[0].clone()],
                later_ids: HashSet::from([msg1_id]), saved_ids: HashSet::from([msg2_id]),
                messages, audit_logs,
                workspace_files: vec![
                    WorkspaceFileItem {
                        id: Uuid::new_v4(),
                        name: "quiet-precision-v5-tokens.json".into(),
                        mime: "application/json".into(),
                        size_bytes: 18_432,
                        created_at: now - chrono::Duration::minutes(24),
                        uploader_id: Some(mem_su),
                        uploader: "苏眠".into(),
                        uploader_avatar_url: Some("bundled:su".into()),
                        channel_id: Some(ch_design),
                        channel_kind: Some("public".into()),
                        channel_name: "产品设计".into(),
                        message_id: Some(msg2_id),
                        parent_id: None,
                    },
                    WorkspaceFileItem {
                        id: Uuid::new_v4(),
                        name: "design-system-spec-v5.pdf".into(),
                        mime: "application/pdf".into(),
                        size_bytes: 2_458_624,
                        created_at: now - chrono::Duration::hours(4),
                        uploader_id: Some(mem_lin),
                        uploader: "林一".into(),
                        uploader_avatar_url: Some("bundled:lin".into()),
                        channel_id: Some(ch_design),
                        channel_kind: Some("public".into()),
                        channel_name: "产品设计".into(),
                        message_id: Some(msg1_id),
                        parent_id: None,
                    },
                    WorkspaceFileItem {
                        id: Uuid::new_v4(),
                        name: "nsh-layout-audit.png".into(),
                        mime: "image/png".into(),
                        size_bytes: 412_800,
                        created_at: now - chrono::Duration::days(1),
                        uploader_id: Some(mem_chen),
                        uploader: "陈可".into(),
                        uploader_avatar_url: Some("bundled:chen".into()),
                        channel_id: Some(ch_fe),
                        channel_kind: Some("public".into()),
                        channel_name: "前端开发".into(),
                        message_id: Some(msg3_id),
                        parent_id: None,
                    },
                    WorkspaceFileItem {
                        id: Uuid::new_v4(),
                        name: "release-assets-draft.zip".into(),
                        mime: "application/zip".into(),
                        size_bytes: 5_242_880,
                        created_at: now - chrono::Duration::days(3),
                        uploader_id: Some(mem_su),
                        uploader: "苏眠".into(),
                        uploader_avatar_url: Some("bundled:su".into()),
                        channel_id: None,
                        channel_kind: None,
                        channel_name: String::new(),
                        message_id: None,
                        parent_id: None,
                    },
                ],
                workspace_invites: vec![WorkspaceInviteItem::from_parts("inv-1".into(), "F5D2PUGT".into(), "member".into(), "https://oarchat.com/invite/#code=F5D2PUGT".into(), 3, Some(20), now + chrono::Duration::days(7), true, locale)],
                active_sessions: vec![DeviceSessionItem { id: "sess-local".into(), device_name: "OarChat Pure Rust NSH".into(), platform: "macos".into(), ip: "127.0.0.1".into(), last_used_at: Some(now), current: true }],
            }
        }
    }
}

macro_rules! define_client_store {
    (
        ($c:ident : $cty:ty)
        sig_def { $( $sdf:ident : $sdt:ty ),* $(,)? }
        sig_true { $( $stf:ident ),* $(,)? }
        stored_def { $( $vis_d:vis $stdf:ident : $stdt:ty ),* $(,)? }
        custom { $( $vis:vis $cf:ident : $ct:ty = $init:expr ),* $(,)? }
    ) => {
        #[derive(Clone, Copy)]
        pub struct ClientStore {
            $( pub $sdf: Signal<$sdt>, )*
            $( pub $stf: Signal<bool>, )*
            $( $vis_d $stdf: Stored<$stdt>, )*
            $( $vis $cf: $ct, )*
        }
        impl ClientStore {
            fn from_init($c: $cty) -> Self {
                Self {
                    $( $sdf: signal(Default::default()), )*
                    $( $stf: signal(true), )*
                    $( $stdf: stored(Default::default()), )*
                    $( $cf: $init, )*
                }
            }
        }
    };
}

/// RAII single-flight guard held while an OS-native sheet/picker (`PHPickerViewController`,
/// `UIDocumentPickerViewController`, camera) is presenting or open so double-taps or
/// cross-picker triggers cannot collide on iOS `_UISheetPresentationController`.
pub struct NativePickerGuard {
    in_flight: Signal<bool>,
}

impl Drop for NativePickerGuard {
    fn drop(&mut self) {
        let _ = self.in_flight.try_set(false);
    }
}

define_client_store! {
    (c: StoreInit)
    sig_def {
        access_token: Option<String>, refresh_token: Option<String>, ws_connected: bool, ws_connecting: bool, ws_generation: u64,
        session_restoring: bool, session_restore_backoff_pending: bool, connection_grace_active: bool, ws_syncing_visible: bool, ws_consecutive_failures: u32,
        auth_loading: bool, quiet_hours: QuietHours, notification_permission_denied: bool, desktop_attention_seq: u64,
        demo_enabled: bool, demo_sandbox_mode: bool, demo_reset_interval_hours: u64,
        local_demo_active: bool,
        vapid_push_enabled: bool, vapid_public_key: Option<String>,
        unifiedpush_endpoint_input: String, unifiedpush_saved_endpoint: Option<String>,
        unifiedpush_busy: bool,
        workspace_guests: Vec<oarchat_protocol::models::WorkspaceGuestDto>,
        guests_loading: bool,
        guest_invite_email: String,
        guest_invite_name: String,
        guest_invite_channel_ids: Vec<Uuid>,
        guest_invite_busy: bool,
        magic_link_preview: Option<oarchat_protocol::models::MagicLinkPreviewDto>,
        magic_link_token: String,
        magic_link_busy: bool,
        integration_templates: Vec<oarchat_protocol::models::IntegrationTemplateDto>,
        integration_target_channel_id: Option<Uuid>,
        integration_secret_input: String,
        integration_created_url: Option<String>,
        integration_busy: bool,
        sso_config: Option<oarchat_protocol::models::WorkspaceSsoConfigDto>,
        sso_protocol: String,
        sso_enabled: bool,
        sso_enforce: bool,
        sso_domains_input: String,
        sso_oidc_issuer: String,
        sso_oidc_client_id: String,
        sso_oidc_client_secret: String,
        sso_oidc_auth_url: String,
        sso_oidc_token_url: String,
        sso_oidc_jwks_uri: String,
        sso_saml_idp_entity: String,
        sso_saml_sso_url: String,
        sso_saml_cert: String,
        sso_wl_title: String,
        sso_wl_subtitle: String,
        sso_wl_logo: String,
        sso_wl_hide_brand: bool,
        sso_busy: bool,
        pending_sso_verifier: Option<String>,
        scim_tokens: Vec<oarchat_protocol::models::ScimTokenDto>,
        scim_token_name_input: String,
        scim_last_created_token: Option<String>,
        scim_busy: bool,
        workspace_subview: Option<WorkspaceOverviewSubView>,
        sso_discover_result: Option<oarchat_protocol::models::SsoDiscoverResponse>,
        client_tos_url: Option<String>, client_privacy_url: Option<String>,
        advanced_resyncing: Option<u64>, advanced_clearing_cache: bool,
        local_cache_size_bytes: Option<u64>,
        mentions_unread_only: bool, mentions_loading: bool, mentions_fetch_seq: u64,
        mentions_channel_filter: Option<Uuid>, mobile_dms_unread_only: bool,
        channel_drafts: HashMap<Uuid, ChannelDraftPreview>,
        later_loading: bool, later_fetch_seq: u64,
        later_meta: HashMap<Uuid, LaterMeta>, saved_loading: bool, saved_fetch_seq: u64,
        saved_meta: HashMap<Uuid, SavedMeta>, pinned_loading: bool, pinned_fetch_seq: u64,
        pinned_meta: HashMap<Uuid, PinnedMeta>, threads_loading: bool, threads_marking_all_read: bool,
        thread_replies_loading_root: Option<Uuid>, thread_replies_fetching_root: Option<Uuid>,
        thread_open_seq: u64, thread_send_seq: u64, thread_scroll_to_bottom_seq: u64,
        thread_scroll_to_bottom_animate: bool, thread_show_scroll_to_bottom: bool,
        thread_unread_below_count: u32, thread_scroll_to_message_request: Option<Uuid>,
        threads_fetch_seq: u64, threads_channel_filter: Option<Uuid>,
        threads_search_query: String, threads_mobile_search_open: bool, channel_notify_menu_open: bool,
        files_loading: bool, files_loading_more: bool, files_has_more: bool, files_load_error: Option<String>,
        files_fetch_seq: u64, files_search_seq: u64,
        files_cursor_created_at: Option<DateTime<Utc>>, files_cursor_id: Option<Uuid>,
        files_channel_filter: Option<Uuid>, files_only_mine: bool, files_search_query: String,
        files_downloading_ids: HashSet<Uuid>, files_deleting_ids: HashSet<Uuid>,
        workspace_menu_open: bool, user_menu_source: u8, audit_query: String, audit_has_more: bool,
        audit_last_id: Option<i64>, audit_expanded_id: Option<String>, audit_show_raw_json: bool,
        audit_loading: bool, audit_exporting: bool, audit_system_only: bool, audit_fetch_seq: u64, audit_load_error: Option<String>,
        audit_expanded_ids: HashSet<String>, audit_raw_json_ids: HashSet<String>,
        settings_member_query: String, invites_drawer_expanded: bool, mobile_settings_detail_open: bool, mobile_settings_direct_detail: bool,
        highlighted_message_id: Option<Uuid>, scroll_to_message_request: Option<Uuid>,
        jump_context_loading: Option<Uuid>, channel_has_newer_gap: Option<Uuid>, scroll_to_bottom_seq: u64,
        scroll_to_bottom_animate: bool, channel_send_seq: u64,
        channel_page_scroll_req: (i8, u64), mobile_tab_scroll_top_req: (u8, u64),
        channel_open_seq: u64, channel_scroll_anchors: HashMap<Uuid, Uuid>,
        inline_editing_message_id: Option<Uuid>, inline_edit_draft: String, inline_edit_original_body: String, inline_edit_composing: bool, inline_edit_in_thread: bool,
        insert_link_text: String, insert_link_url: String, emoji_search_query: String, emoji_category: usize,
        emoji_target_message_id: Option<Uuid>, reaction_picker_anchor: ReactionPickerAnchor,
        emoji_skin_tone: String, composer_preview_mode: bool,
        composer_emoji_open: bool, composer_plus_menu_open: bool, composer_editor_mounted: bool,
        mention_picker_query: String, mention_picker_online_only: bool, mention_picker_for_thread: bool,
        mention_picker_multi_select: bool, mention_picker_selected_ids: Vec<String>,
        composer_mention_manual_open: bool, thread_mention_manual_open: bool,
        composer_editor_action: Option<(u64, ComposerEditorAction)>, composer_editor_action_seq: u64,
        composer_selected_text: String, join_invite_code_input: String, maintenance_banner: Option<String>,
        history_loading: bool, history_load_error: bool, history_more_confirmed: bool,
        first_unread_message_id: Option<Uuid>, pending_unread_read_seq: Option<(Uuid, i64)>, unread_below_count: u32,
        composer_selection: (usize, usize), composer_drag_hover: bool,
        avatar_crop_bytes: Option<(String, String, Vec<u8>)>, avatar_crop_dims: Option<(u32, u32)>, avatar_crop_preview_uri: Option<SharedString>,
        avatar_crop_pan_x: f32, avatar_crop_pan_y: f32, avatar_crop_rotation_turns: i32,
        avatar_crop_busy: bool, avatar_crop_error: Option<String>,
        avatar_picker_selected_id: String, avatar_picker_busy: bool, avatar_picker_error: Option<String>,
        file_preview_content: Option<(Uuid, String)>,
        file_preview_parsed: Option<(Uuid, std::sync::Arc<crate::file_preview::ParsedFilePreview>)>,
        file_preview_error: Option<(Uuid, crate::file_preview::FilePreviewDecodeError)>,
        file_preview_loading_id: Option<Uuid>,
        file_preview_truncated: bool,
        file_preview_request_seq: u64,
        web_share_ready_bytes: Option<(Uuid, Vec<u8>)>,
        lightbox_mobile_sheet_open: bool,
        video_mobile_sheet_open: bool,
        lightbox_rotation_deg: i32, search_seq: u64, highlight_seq: u64, unfurl_inflight: HashSet<String>,
        code_block_wrap_ids: HashSet<String>, copied_code_block_ids: HashSet<String>,
        code_block_expanded_ids: HashSet<String>, details_expanded_ids: HashSet<String>,
        revealed_spoiler_ids: HashSet<String>, composer_large_paste: Option<String>,
        composer_expanded: bool, composer_auto_convert_undo: Option<(Uuid, String)>,
        expanded_long_messages: HashSet<Uuid>, inline_snippet_previews: HashMap<Uuid, String>,
        pending_outbox_grace_ids: HashSet<Uuid>,
        markdown_source_mode: bool,
        collapsed_link_previews: HashSet<String>, pending_oauth_pkce: Option<(String, String, String)>,
        current_avatar_preset: Option<String>, current_avatar_preset_file_id: Option<Uuid>, members_query: String, command_palette_open: bool,
        command_palette_filter_menu_open: u8,
        command_query: String, command_channel_filter: Option<Uuid>, command_sender_filter: Option<Uuid>,
        command_selected_index: usize, command_search_loading: bool, search_results: Vec<ChatMessageItem>,
        lightbox_zoom: ZoomViewportState, toast: Option<(String, OpsToastTone)>, toast_generation: u64,
        auth_email: String, auth_password: String, auth_password_confirm: String, auth_show_password: bool,
        auth_show_password_confirm: bool, auth_display_name: String, auth_register_code: String,
        auth_register_sending_code: bool, auth_register_cooldown_secs: u32, auth_register_cooldown_gen: u64,
        auth_reset_token: String, auth_status_banner: Option<String>,
        auth_status_banner_is_error: bool, auth_status_banner_go_signin: bool,
        forgot_reset_sending: bool, forgot_reset_busy: bool,
        forgot_reset_cooldown_secs: u32, forgot_reset_cooldown_gen: u64,
        forgot_reset_cooldown_email: String, forgot_reset_req_seq: u64,
        forgot_reset_feedback: Option<(String, bool)>, forgot_reset_go_register: bool,
        forgot_reset_confirm_pw: String, forgot_reset_show_pw: bool, forgot_reset_show_confirm: bool,
        pending_unauth_auth_stage: Option<AuthStage>,
        pending_post_auth_action: Option<PendingPostAuthAction>,
        channel_categories: Vec<ChannelCategoryItem>, channel_directory: Vec<ChannelItem>,
        channel_webhooks: Vec<WebhookItem>, oauth_providers: Vec<OAuthProviderItem>,
        active_thread_root_id: Option<Uuid>, hovered_message_id: Option<Uuid>, hover_menu_open: bool,
        context_menu_message_id: Option<Uuid>, context_menu_in_thread: bool, image_context_menu_key: Option<u64>, link_context_menu_key: Option<u64>, sidebar_drop_target: Option<SidebarDropTarget>,
        multi_select_ids: HashSet<Uuid>, show_scroll_to_bottom: bool, typing_indicator: Option<String>,
        composer_draft: String, composer_composing: bool, composer_popup_open: bool, composer_mentions: Vec<DraftMention>,
        formatting_bar_open: bool, pending_attachments: Vec<AttachmentItem>, uploading_files: Vec<(Uuid, String)>,
        instant_reused_file_ids: HashSet<Uuid>,
        upload_items: Vec<ComposerUploadItem>,
        channel_attachment_drafts: HashMap<Uuid, ChannelAttachmentDraft>,
        thread_attachment_drafts: HashMap<Uuid, ChannelAttachmentDraft>,
        thread_reply_draft: String, thread_composing: bool, thread_pending_attachments: Vec<AttachmentItem>,
        thread_upload_items: Vec<ComposerUploadItem>, thread_formatting_bar_open: bool,
        thread_emoji_open: bool, emoji_picker_for_thread: bool,
        thread_editing_message_id: Option<Uuid>, thread_editing_original_body: String, stashed_thread_pre_edit_draft: Option<String>,
        editing_message_id: Option<Uuid>, editing_original_body: String, stashed_pre_edit_draft: Option<(String, Vec<DraftMention>, Option<String>)>,
        reply_targets: HashMap<Uuid, MessageQuoteItem>,
        current_user_id: Option<Uuid>, current_user_email_verified: bool, current_user_status: String,
        current_user_status_emoji: String, current_user_status_text: String,
        current_user_status_expires_at: Option<DateTime<Utc>>,
        pending_email_verify_refresh: bool, reopen_change_password_after_verify: bool,
        email_verify_cooldown_secs: u32, email_verify_cooldown_gen: u64,
        email_verify_busy: bool, email_verify_req_seq: u64, email_verify_feedback: Option<(String, bool)>,
        new_channel_name: String, new_channel_topic: String, new_channel_private: bool,
        new_channel_category_id: Option<Uuid>, new_channel_member_ids: Vec<Uuid>, new_channel_member_query: String,
        invite_email_input: String, invite_email_chips: Vec<String>,
        invite_email_note_input: String, invite_email_banner: Option<(String, bool)>,
        invite_link_note_input: String, invite_link_error: Option<String>, invite_show_link_options: bool,
        invites_loading: bool, invites_creating_quick: bool, invites_resending_id: Option<String>,
        invites_history_expanded: bool,
        verify_code_input: String, password_current_input: String, password_new_input: String,
        password_confirm_input: String, password_code_input: String,
        password_busy: bool, password_sending_code: bool, password_cooldown_secs: u32, password_cooldown_gen: u64,
        password_error: Option<String>, password_info: Option<String>,
        profile_edit_input: String, profile_edit_busy: bool, profile_edit_error: Option<String>,
        sessions_loading: bool, sessions_error: Option<String>, sessions_revoking_others: bool,
        sessions_revoking_ids: HashSet<String>,
        status_draft_emoji: String, status_draft_text: String, status_draft_expiry_key: String,
        status_draft_existing_expiry: Option<DateTime<Utc>>, status_editor_busy: bool, status_editor_error: Option<String>,
        emoji_picker_for_status: bool,
        new_workspace_name_input: String,
        rename_workspace_busy: bool, rename_workspace_error: Option<String>,
        billing_loading: bool, billing_error: Option<String>,
        billing_busy_action: Option<String>, billing_user_selected_yearly: Option<bool>,
        mobile_store_compliance_override: Option<bool>,
        new_webhook_name_input: String, new_category_name_input: String, rename_category_name_input: String,
        privacy_export_dm_consent: bool, new_export_passphrase_input: String, new_siem_token_name_input: String,
        personal_export_jobs: Vec<ExportJobItem>,
        desktop_update_state: DesktopUpdateState,
        desktop_update_sidebar_dismissed: bool,
        desktop_update_skipped_version: Option<String>,
        desktop_update_beta_available: bool,
        desktop_update_signed_configured: bool,
        desktop_update_check_seq: u64,
        desktop_update_last_checked_at: Option<DateTime<Utc>>,
        session_restore_retry_actions_visible: bool,
        media_staging: Option<crate::media_staging::MediaStagingState>,
        stashed_media_staging: Vec<crate::media_staging::MediaStagingState>,
        pending_media_auto_send: Option<crate::media_staging::PendingMediaAutoSend>,
        internal_only_msg_ids: HashSet<Uuid>,
        message_icon_emojis: HashMap<Uuid, String>,
        ephemeral_messages: Vec<EphemeralMessageItem>,
        card_action_inflight: HashSet<Uuid>,
        email_reply_open_msg: Option<Uuid>,
        email_reply_draft: String,
        email_reply_busy: bool,
        channel_integrations_tab: u8,
        channel_email_inboxes: HashMap<Uuid, oarchat_protocol::ChannelEmailInboxDto>,
        email_inbox_domains_draft: String,
        email_inbox_busy: bool,
        scheduled_messages: Vec<oarchat_protocol::ScheduledMessageDto>,
        scheduled_messages_loading: bool,
        composer_schedule_menu_open: bool,
        schedule_draft_text: String,
        schedule_draft_when: String,
        schedule_draft_recurrence: String,
        schedule_draft_ephemeral: bool,
        schedule_draft_busy: bool,
        workspace_bots: Vec<oarchat_protocol::WorkspaceBotDto>,
        workspace_bots_loading: bool,
        workspace_bots_error: Option<String>,
        custom_slash_commands: Vec<oarchat_protocol::CustomSlashCommandDto>,
        custom_slash_commands_loading: bool,
        custom_slash_commands_error: Option<String>,
        developer_tab: u8,
        developer_curl_tab: u8,
        developer_docs_open: bool,
        developer_docs_audience: u8,
        developer_docs_lang: u8,
        developer_docs_mobile_acc: u8,
        bot_form_name: String,
        bot_form_emoji: String,
        bot_form_avatar_file_id: Option<Uuid>,
        bot_form_avatar_uploading: bool,
        bot_emoji_picker_open: bool,
        bot_emoji_search: String,
        bot_form_desc: String,
        bot_form_scopes: Vec<String>,
        bot_form_channel_ids: Vec<Uuid>,
        bot_form_enabled: bool,
        bot_form_busy: bool,
        bot_form_error: Option<String>,
        slash_form_cmd: String,
        slash_form_desc: String,
        slash_form_hint: String,
        slash_form_url: String,
        slash_form_ephemeral: bool,
        slash_form_enabled: bool,
        slash_form_busy: bool,
        slash_form_error: Option<String>,
    }
    sig_true {
        channels_expanded, dms_expanded, privacy_show_online,
        privacy_typing_indicators, enter_to_send, desktop_notifications_enabled, auto_follow_threads,
        link_previews_enabled, has_more_history, thread_following, billing_yearly,
        desktop_update_auto_download,
    }
    stored_def {
        pub typing_indicator_gen: u64, pub draft_dirty: bool, pub escape_consumed_in_tick: bool,
        pub known_nonempty_draft_channels: HashSet<Uuid>, pub recent_channel_lru: VecDeque<Uuid>,
        pub workspaces_list_sync_seq: u64, pub workspace_revoke_seq: HashMap<Uuid, u64>,
        pub workspace_channels_sync_seq: HashMap<Uuid, u64>,
        pub workspace_wildcard_grant_seq: HashMap<Uuid, u64>,
        pub pending_invite_switch: Option<(Uuid, u64)>,
        pub latest_invite_req_seq: u64,
        pub latest_channel_nav_seq: u64,
        pub known_workspace_channels: HashMap<Uuid, HashSet<Uuid>>,
        pub last_active_channels: HashMap<Uuid, Uuid>,
        pub boot_restored_optimistically: bool,
        pub boot_snapshot_origin: Option<String>,
        pub session_restore_inflight: (u64, bool),
        pub session_restore_retry_attempt: u32,
        pub connection_grace_gen: u64,
        pub ws_syncing_gen: u64,
        pub ws_last_rx_ms: i64,
        pub ws_probe_gen: u64,
        pub session_token_origin: Option<String>,
        pub deep_link_pinned_origin: Option<String>,
        pub workspace_hydration_count: u64,
        pub channel_purge_seq: HashMap<Uuid, u64>,
        pub channel_rejoin_seq: HashMap<Uuid, u64>,
        pub pending_hide_direct_channels: HashSet<Uuid>,
        pub pending_granted_channel_hints: HashMap<Uuid, (String, String)>,
        pub pref_sync_gen: u64, pub pref_sync_inflight: Option<u64>, pub pref_sync_pending: bool,
        pub preferences_authoritative: bool,
        pub focus_timer_gen: u64,
        pub status_timer_gen: u64,
        pub channel_notify_mut_seq: u64, pub channel_notify_inflight_token: HashMap<Uuid, u64>,
        pub channel_notify_sync: HashMap<Uuid, ChannelNotifySyncState>,
        pub channel_notify_levels: HashMap<Uuid, (String, bool)>,
        pub notification_click_targets: VecDeque<(String, Uuid, Uuid, Option<Uuid>, Uuid)>,
        pub pending_notification_jump: Option<(Uuid, Uuid, Option<Uuid>, Uuid)>,
        pub pending_support_deep_link: Option<(Uuid, Uuid)>,
        pub jump_context_req_seq: u64,
        pub message_edit_seq: u64,
        pub message_edit_versions: HashMap<Uuid, u64>,
        pub message_edit_confirmed_base: HashMap<Uuid, (u64, MessageEditSnapshot, bool)>,
        pub message_edit_last_confirmed_ver: HashMap<Uuid, u64>,
        pub channel_read_sync: HashMap<Uuid, ChannelReadSyncState>,
        pub thread_read_sync: HashMap<Uuid, ChannelReadSyncState>,
        pub pin_mut_seq: u64, pub pin_sync: HashMap<Uuid, PinSyncState>,
        pub cancelled_media_staging_sessions: HashSet<Uuid>,
        pub ws_pin_state_seq: HashMap<Uuid, (Uuid, u64, bool)>,
        pub orphan_file_deletes: HashMap<Uuid, OrphanFileDeleteRecord>,
        pub orphan_file_delete_queue: VecDeque<Uuid>,
        pub orphan_file_delete_draining: bool,
        pub active_upload_remote_files: HashMap<Uuid, (Uuid, u64)>,
        pub active_upload_cancels: HashMap<Uuid, std::sync::Arc<std::sync::atomic::AtomicBool>>,
        pub known_workspace_file_hashes: HashSet<(Uuid, String, u64)>,
        pub known_workspace_file_sizes: HashSet<(Uuid, u64)>,
        pub dm_consent_gen: u64, pub dm_consent_inflight: bool, pub dm_consent_inflight_sgen: Option<u64>,
        pub dm_consent_desired: Option<bool>, pub dm_consent_confirmed: Option<bool>,
        pub file_url_inflight: HashSet<(Uuid, MediaVariant)>, pub media_active_count: usize,
        pub media_queue: VecDeque<MediaFetchJob>,
        pub pending_live_media_resolutions: HashMap<(Uuid, MediaVariant), (String, bool)>,
        pub direct_url_expiries: HashMap<(Uuid, MediaVariant), DateTime<Utc>>,
        pub avatar_retry_timer_armed: bool,
        pub avatar_auto_retry_counts: HashMap<Uuid, u8>,
        pub last_foreground_members_refresh_ms: i64,
        pub thumbhash_inflight: HashSet<Uuid>,
        pub thumbhash_queue: VecDeque<(Uuid, String, u64, u64, u64)>, pub thumbhash_drain_scheduled: bool,
        pub unfurl_active_count: usize, pub unfurl_queue: VecDeque<(String, u64, u64, u64)>,
        pub link_preview_remote_images: HashMap<String, String>,
        pub link_preview_remote_avatars: HashMap<String, String>,
        pub unfurl_image_inflight: HashSet<String>,
        pub unfurl_avatar_inflight: HashSet<String>,
        pub unfurl_image_active_count: usize,
        pub unfurl_image_queue: VecDeque<(String, String, LinkPreviewItem, u64, u64, u64)>,
        pub emoji_memory_records: Vec<EmojiMemoryRecord>,
        pub emoji_memory_loaded_user: Option<Uuid>,
        pub emoji_skin_tone_dirty: bool,
        pub emoji_skin_tone_updated_ms: i64,
        pub emoji_sync_gen: u64,
        pub emoji_sync_inflight: Option<u64>,
        pub emoji_sync_pending: bool,
        pub bot_form_avatar_upload_seq: u64,
        online_watchers: WatcherMap<Uuid, bool>,
    }
    custom {
        pub live_mode: Signal<bool> = signal(c.live_mode),
        pub session_identity_verified: Signal<bool> = signal(!c.live_mode),
        pub api_base_url: Signal<String> = signal(c.base_url),
        pub session_generation: Signal<u64> = signal(crate::local_cache::current_session_generation()),
        pub viewport: Signal<ViewportProfile> = c.viewport_sig,
        pub viewport_height: Signal<f32> = c.viewport_height_sig,
        pub fold_geometry: Signal<oarchat_ui::FoldGeometry> = c.fold_geometry_sig,
        pub locale_preference: Signal<LocalePreference> = signal(c.initial_locale_pref),
        pub locale: Signal<Locale> = signal(c.initial_locale),
        pub theme: Signal<ThemePreference> = signal(c.initial_theme),
        pub density: Signal<MessageDensity> = signal(c.initial_density),
        pub desktop_update_channel: Signal<DesktopUpdateChannel> = signal(DesktopUpdateChannel::Stable),
        pub desktop_app_version: Signal<String> = signal(crate::desktop_updater::initial_app_version()),
        pub focus_mode: Signal<FocusModeState> = c.focus_mode_sig,
        pub endpoint_region: Signal<EndpointRegion> = signal(EndpointRegion::LocalDev),
        pub notify_scope: Signal<String> = signal("mentions".to_string()),
        pub thread_unread_counts: Signal<HashMap<Uuid, u32>> = c.thread_unread_counts_sig,
        pub external_channel_unread_counts: Signal<HashMap<Uuid, ExternalChannelUnread>> = c.external_channel_unread_counts_sig,
        pub audit_category: Signal<String> = signal("all".to_string()),
        pub audit_actor_filter: Signal<String> = signal("all".to_string()),
        pub audit_time_filter: Signal<String> = signal("all".to_string()),
        pub recent_emojis: Signal<Vec<String>> = signal(default_recent_emojis()),
        pub composer_typing_last: Stored<(Uuid, i64)> = stored((Uuid::nil(), 0)),
        pub avatar_crop_zoom: Signal<f32> = signal(1.0),
        pub workspace_generation: Stored<u64> = stored(1),
        pub cache_generation: Stored<u64> = stored(1),
        pub(crate) email_inbox_sync: Stored<crate::integrations_api::EmailInboxSyncStore> = stored(crate::integrations_api::EmailInboxSyncStore::new()),
        pub resolved_file_urls: PerKeyLru<(Uuid, MediaVariant), SharedString> = PerKeyLru::new(MAX_RESOLVED_FILE_URL_CACHE, MAX_RESOLVED_FILE_URL_BYTES),
        pub resolved_avatar_urls: PerKeyLru<Uuid, SharedString> = PerKeyLru::new(MAX_RESOLVED_AVATAR_URL_CACHE, MAX_RESOLVED_AVATAR_URL_BYTES),
        pub media_retry_epoch: Signal<u64> = signal(0),
        pub file_url_negative_cache: Stored<TtlKeySet<(Uuid, MediaVariant)>> = stored(TtlKeySet::new(MAX_MEDIA_NEGATIVE_CACHE)),
        pub thumbhash_srcs: PerKeyLru<Uuid, ImageSrc> = PerKeyLru::new(MAX_THUMBHASH_URI_CACHE, MAX_THUMBHASH_BYTES),
        pub resolved_media_dimensions: PerKeyLru<Uuid, (u32, u32)> = PerKeyLru::new(MAX_THUMBHASH_URI_CACHE, 64 * 1024),
        pub video_poster_settled: PerKeyLru<Uuid, bool> = PerKeyLru::new(MAX_MEDIA_NEGATIVE_CACHE, 64 * 1024),
        pub thumbhash_negative_cache: Stored<FifoSet<Uuid>> = stored(FifoSet::new(MAX_MEDIA_NEGATIVE_CACHE)),
        pub saved_items: Signal<Vec<ChatMessageItem>> = signal(c.seed.saved_items),
        pub later_items: Signal<Vec<ChatMessageItem>> = signal(c.seed.later_items),
        pub pinned_items: Signal<Vec<ChatMessageItem>> = signal(c.seed.pinned_items),
        pub unfurl_negative_cache: Stored<TtlKeySet<String>> = stored(TtlKeySet::new(MAX_UNFURL_NEGATIVE_CACHE)),
        pub unfurl_image_backoff: Stored<TtlKeySet<String>> = stored(TtlKeySet::new(MAX_UNFURL_NEGATIVE_CACHE)),
        pub recently_deleted_message_ids: Stored<FifoSet<Uuid>> = stored(FifoSet::new(256)),
        pub bot_rotate_inflight: Stored<HashSet<Uuid>> = stored(HashSet::new()),
        pub slash_rotate_inflight: Stored<HashSet<Uuid>> = stored(HashSet::new()),
        pub pending_secret_overlays: Stored<VecDeque<ActiveOverlay>> = stored(VecDeque::new()),
        pub parsed_markdown_cache: PerKeyLru<(u64, u64), CachedMarkdownEntry> = PerKeyLru::from_lru(c.initial_md_cache),
        pub collapsed_category_ids: Signal<HashSet<Uuid>> = signal(load_persisted_collapsed_categories()),
        pub screen_capture_protection: Signal<bool> = signal(load_persisted_screen_capture_protection()),
        pub custom_shortcuts: Signal<CustomShortcuts> = signal(load_persisted_custom_shortcuts()),
        pub online_user_ids: Signal<HashSet<Uuid>> = c.online_user_ids_sig,
        pub qr_svg_cache: Stored<ByteBoundedLru<String, SharedString>> = stored(ByteBoundedLru::new(8, 256 * 1024)),
        pub max_message_chars: Signal<usize> = signal(DEFAULT_MAX_MESSAGE_CHARS),
        pub max_draft_chars: Signal<usize> = signal(DEFAULT_MAX_MESSAGE_CHARS),
        pub inline_snippet_inflight: Stored<HashSet<Uuid>> = stored(HashSet::new()),
        pub local_snippet_bodies: Stored<HashMap<Uuid, String>> = stored(HashMap::new()),
        pub active_channel_messages_memo: Memo<Arc<Vec<ChatMessageItem>>> = c.active_channel_messages_memo,
        pub member_index_memo: Memo<Arc<MemberIndex>> = c.member_index_memo,
        pub mention_names_memo: Memo<Arc<MentionNameIndex>> = c.mention_names_memo,
        pub active_channel_meta_memo: Memo<Option<ActiveChannelMeta>> = c.active_channel_meta_memo,
        pub channel_unread_map_memo: Memo<Arc<HashMap<Uuid, (u32, u32)>>> = c.channel_unread_map_memo,
        pub unread_summary_memo: Memo<UnreadSummary> = c.unread_summary_memo,
        pub viewport_flags_memo: Memo<ViewportFlags> = c.viewport_flags_memo,
        pub viewport_chrome_memo: Memo<oarchat_ui::WindowChromeInsets> = c.viewport_chrome_memo,
        pub reduce_motion_memo: Memo<bool> = c.reduce_motion_memo,
        pub meeting_cards: Signal<HashMap<Uuid, oarchat_protocol::models::MeetingCardDto>> = c.meeting_cards_sig,
        pub has_any_meeting_cards_memo: Memo<bool> = c.has_any_meeting_cards_memo,
        pub notebook_cards: Signal<HashMap<Uuid, oarchat_protocol::notebook::NotebookCardDto>> = c.notebook_cards_sig,
        pub has_any_notebook_cards_memo: Memo<bool> = c.has_any_notebook_cards_memo,
        pub structured_cards: Signal<HashMap<Uuid, oarchat_protocol::StructuredCardDto>> = c.structured_cards_sig,
        pub has_any_structured_cards_memo: Memo<bool> = c.has_any_structured_cards_memo,
        pub email_metas: Signal<HashMap<Uuid, oarchat_protocol::EmailMessageMetaDto>> = c.email_metas_sig,
        pub has_any_email_metas_memo: Memo<bool> = c.has_any_email_metas_memo,
        pub notebook: crate::notebook_state::NotebookClientState = c.notebook,
        pub support: crate::support_state::SupportClientState = crate::support_state::SupportClientState::new(),
        pub analytics_cards: Signal<HashMap<Uuid, oarchat_protocol::AnalyticsCardDto>> = c.analytics_cards_sig,
        pub has_any_analytics_cards_memo: Memo<bool> = c.has_any_analytics_cards_memo,
        pub analytics: crate::analytics_state::AnalyticsClientState = c.analytics,
        pub monitor_cards: Signal<HashMap<Uuid, oarchat_protocol::MonitorCardDto>> = c.monitor_cards_sig,
        pub has_any_monitor_cards_memo: Memo<bool> = c.has_any_monitor_cards_memo,
        pub monitor: crate::monitor_state::MonitorClientState = c.monitor,
        pub issue_cards: Signal<HashMap<Uuid, oarchat_protocol::IssueCardDto>> = c.issue_cards_sig,
        pub has_any_issue_cards_memo: Memo<bool> = c.has_any_issue_cards_memo,
        pub issues: crate::issues_state::IssuesClientState = c.issues,
        pub auth_stage: Signal<AuthStage> = signal(c.initial_auth),
        pub rail_view: Signal<RailView> = signal(RailView::Home),
        pub mobile_tab: Signal<MobileTab> = signal(MobileTab::Home),
        pub mobile_messages_segment: Signal<MobileMessagesSegment> = signal(MobileMessagesSegment::Directs),
        pub threads_filter: Signal<ThreadsFilter> = signal(ThreadsFilter::All),
        pub files_category: Signal<crate::attachments::WorkspaceFileCategory> = signal(crate::attachments::WorkspaceFileCategory::All),
        pub files_sort: Signal<FilesSortOrder> = signal(FilesSortOrder::Newest),
        pub files_view_mode: Signal<FilesViewMode> = signal(FilesViewMode::List),
        pub mobile_chat_open: Signal<bool> = signal(c.initial_mobile_chat),
        pub native_picker_in_flight: Signal<bool> = signal(false),
        pub right_panel: Signal<RightPanel> = signal(RightPanel::None),
        pub sidebar_collapsed_desktop: Signal<bool> = signal(false),
        pub home_views_folded: Signal<bool> = signal(false),
        pub active_workspace_app: Signal<Option<WorkspaceAppId>> = signal(None),
        pub pinned_rail_apps: Signal<Vec<WorkspaceAppId>> = signal(Vec::new()),
        pub apps_sidebar_collapsed: Signal<bool> = signal(false),
        pub apps_switcher_menu_open: Signal<bool> = signal(false),
        pub apps_rail_popover_open: Signal<bool> = signal(false),
        pub apps_pin_cap_notice: Signal<bool> = signal(false),
        pub apps_view_mode: Signal<AppsViewMode> = signal(AppsViewMode::Grid),
        pub apps_mobile_search_open: Signal<bool> = signal(false),
        pub apps_mobile_sheet_app: Signal<Option<WorkspaceAppId>> = signal(None),
        pub apps_search_query: Signal<String> = signal(String::new()),
        pub apps_category_filter: Signal<WorkspaceAppCategory> = signal(WorkspaceAppCategory::All),
        pub sidebar_auto_tucked: Signal<bool> = signal(false),
        pub pad_sidebar_drawer_open: Signal<bool> = signal(false),
        pub members_filter: Signal<MembersFilter> = signal(MembersFilter::All),
        pub settings_open: Signal<bool> = signal(c.initial_settings_open),
        pub settings_section: Signal<SettingsSection> = signal(SettingsSection::Account),
        pub settings_hydration_count: Signal<usize> = signal(0),
        pub command_category: Signal<SearchCategory> = signal(SearchCategory::All),
        pub overlay: Signal<Option<ActiveOverlay>> = c.overlay_sig,
        pub auth_register_step: Signal<u8> = signal(1),
        pub forgot_reset_step: Signal<u8> = signal(1),
        pub workspaces: Signal<Vec<WorkspaceItem>> = signal(c.seed.workspaces),
        pub active_workspace_id: Signal<Uuid> = signal(c.seed.ws_id),
        pub channels: Signal<Vec<ChannelItem>> = c.channels_sig,
        pub active_channel_id: Signal<Uuid> = c.active_channel_id_sig,
        pub messages: Signal<Vec<ChatMessageItem>> = c.messages_sig,
        pub members: Signal<Vec<MemberItem>> = c.members_sig,
        pub audit_logs: Signal<Vec<AuditLogItem>> = signal(c.seed.audit_logs),
        pub mentions_list: Signal<Vec<ChatMessageItem>> = c.mentions_list_sig,
        pub mentions_meta: Signal<HashMap<Uuid, MentionMeta>> = c.mentions_meta_sig,
        pub threads_list: Signal<Vec<ChatMessageItem>> = c.threads_list_sig,
        pub threads_meta: Signal<HashMap<Uuid, ThreadSummaryMeta>> = c.threads_meta_sig,
        pub followed_thread_ids: Signal<HashSet<Uuid>> = c.followed_thread_ids_sig,
        pub later_ids: Signal<HashSet<Uuid>> = signal(c.seed.later_ids),
        pub saved_ids: Signal<HashSet<Uuid>> = signal(c.seed.saved_ids),
        pub workspace_files: Signal<Vec<WorkspaceFileItem>> = signal(c.seed.workspace_files),
        pub workspace_invites: Signal<Vec<WorkspaceInviteItem>> = signal(c.seed.workspace_invites),
        pub billing_summary: Signal<BillingSummary> = signal(if c.live_mode {
            BillingSummary::default()
        } else {
            BillingSummary { plan_name: "Cloud Team".into(), plan_tier: "team".into(), self_hosted_unrestricted: false, active_seats: 12, seat_limit: 50, storage_used_mb: 142, storage_limit_mb: 102_400, renewal_date: "2027-01-01".into(), status: "active".into() }
        }),
        pub workspace_billing: Signal<Option<WorkspaceBillingState>> = signal(if c.live_mode {
            None
        } else {
            Some(WorkspaceBillingState::new(demo_workspace_billing(c.seed.ws_id)))
        }),
        pub export_mode_selected: Signal<String> = signal("workspace_migration".to_string()),
        pub migration_subtab: Signal<String> = signal("import".to_string()),
        pub import_selected_source: Signal<String> = signal("slack".to_string()),
        pub import_jobs: Signal<Vec<ImportJobItem>> = signal(if c.live_mode {
            Vec::new()
        } else {
            vec![
                ImportJobItem {
                    id: Uuid::from_u128(0x0000_0000_0000_4000_8000_0000_0000_1a01),
                    source: "slack".into(),
                    status: "completed".into(),
                    stage: "done".into(),
                    progress_pct: 100,
                    archive_name: "acme-slack-export-20261218.zip".into(),
                    archive_size_bytes: 184 * 1024 * 1024,
                    include_dms: false,
                    zulip_topic_mode: Some("thread".into()),
                    team_filter: None,
                    channels_imported: 18,
                    messages_imported: 48_920,
                    files_imported: 612,
                    members_created: 4,
                    skipped_count: 0,
                    rollback_available: true,
                    created_label: "12/18 16:40".into(),
                    completed_label: Some("12/18 16:43".into()),
                    created_at_dt: None,
                    completed_at_dt: None,
                    error_message: None,
                },
                ImportJobItem {
                    id: Uuid::from_u128(0x0000_0000_0000_4000_8000_0000_0000_1a02),
                    source: "mattermost".into(),
                    status: "completed".into(),
                    stage: "done".into(),
                    progress_pct: 100,
                    archive_name: "eng-mattermost-bulk.zip".into(),
                    archive_size_bytes: 96 * 1024 * 1024,
                    include_dms: false,
                    zulip_topic_mode: Some("thread".into()),
                    team_filter: Some("engineering".into()),
                    channels_imported: 9,
                    messages_imported: 21_450,
                    files_imported: 185,
                    members_created: 2,
                    skipped_count: 0,
                    rollback_available: false,
                    created_label: "12/15 11:20".into(),
                    completed_label: Some("12/15 11:22".into()),
                    created_at_dt: None,
                    completed_at_dt: None,
                    error_message: None,
                },
            ]
        }),
        pub import_preview: Signal<Option<ImportPreviewState>> = signal(None),
        pub import_wizard_step: Signal<u8> = signal(1),
        pub import_wizard_loading: Signal<bool> = signal(false),
        pub desktop_window_focused: Signal<bool> = signal(true),
        pub import_wizard_active_job_id: Signal<Option<Uuid>> = signal(None),
        pub import_wizard_upload_seq: Signal<u64> = signal(0),
        pub import_poll_gen: Signal<u64> = signal(0),
        pub export_poll_gen: Signal<u64> = signal(0),
        pub personal_export_poll_gen: Signal<u64> = signal(0),
        pub import_slack_token_input: Signal<String> = signal(String::new()),
        pub import_passphrase_input: Signal<String> = signal(String::new()),
        pub import_zulip_topic_mode: Signal<String> = signal("thread".to_string()),
        pub import_reports_cache: Signal<HashMap<Uuid, ImportReportState>> = signal(HashMap::new()),
        pub export_consent: Signal<ExportConsentSummary> = signal(if c.live_mode {
            ExportConsentSummary::default()
        } else {
            ExportConsentSummary { consented_members: 2, total_active_members: 3 }
        }),
        pub export_jobs: Signal<Vec<ExportJobItem>> = signal(if c.live_mode {
            Vec::new()
        } else {
            vec![
                ExportJobItem {
                    id: Uuid::from_u128(0x0000_0000_0000_4000_8000_0000_0000_e001),
                    scope: "workspace_migration".into(),
                    format: "oar_tar_gz".into(),
                    status: "ready".into(),
                    progress_pct: 100,
                    requester_name: "Su Mian".into(),
                    file_name: "acme-studio-20261218.oar.tar.gz".into(),
                    size_bytes: 584 * 1024 * 1024,
                    message_count: 142_810,
                    channel_count: 38,
                    file_count: 1_940,
                    encrypted: true,
                    created_label: "12/18 18:19".into(),
                    expires_label: oarchat_i18n::t_plural(c.initial_locale, "exportExpiresHours", 19, &[]),
                    created_at_dt: None,
                    expires_at_dt: None,
                    channel_id: None,
                    channel_name: None,
                    error_message: None,
                },
                ExportJobItem {
                    id: Uuid::from_u128(0x0000_0000_0000_4000_8000_0000_0000_e002),
                    scope: "workspace_public".into(),
                    format: "zip_html_jsonl".into(),
                    status: "ready".into(),
                    progress_pct: 100,
                    requester_name: "Su Mian".into(),
                    file_name: "acme-studio-public-20261217.zip".into(),
                    size_bytes: 112 * 1024 * 1024,
                    message_count: 94_200,
                    channel_count: 24,
                    file_count: 820,
                    encrypted: false,
                    created_label: "12/17 14:05".into(),
                    expires_label: oarchat_i18n::t_plural(c.initial_locale, "exportExpiresHours", 22, &[]),
                    created_at_dt: None,
                    expires_at_dt: None,
                    channel_id: None,
                    channel_name: None,
                    error_message: None,
                },
            ]
        }),
        pub siem_tokens: Signal<Vec<SiemTokenItem>> = signal(if c.live_mode {
            Vec::new()
        } else {
            vec![SiemTokenItem {
                id: Uuid::from_u128(0x0000_0000_0000_4000_8000_0000_0000_51e1),
                name: "Datadog Prod".into(),
                token_prefix: "oar_siem_••••84f2".into(),
                last_used_label: "2m".into(),
                last_used_at_dt: None,
            }]
        }),
        pub active_sessions: Signal<Vec<DeviceSessionItem>> = signal(c.seed.active_sessions),
        pub link_previews: PerKeyLru<String, Arc<LinkPreviewItem>> = PerKeyLru::new(MAX_LINK_PREVIEW_CACHE, MAX_LINK_PREVIEW_BYTES),
        pub current_user_email: Signal<String> = signal(if c.live_mode { String::new() } else { "demo@oarchat.com".into() }),
        pub current_user_name: Signal<String> = c.current_user_name_sig,
        pub current_user_title: Signal<String> = signal(String::new()),
        pub current_user_avatar_url: Signal<Option<String>> = signal((!c.live_mode).then(|| "bundled:su".to_string())),
        pub rename_workspace_input: Signal<String> = signal("Acme Studio".to_string()),
    }
}

macro_rules! set_defaults {
    ($($sig:expr),+ $(,)?) => { $( $sig.set(Default::default()); )+ };
}
macro_rules! impl_store_inlines {
    ($( $vis:vis fn $name:ident ( $($args:tt)* ) $( -> $ret:ty )? $body:block )*) => {
        impl ClientStore { $( #[inline] $vis fn $name($($args)*) $(-> $ret)? $body )* }
    };
}

impl_store_inlines! {
    pub fn init_live() -> Self {
        let s = Self::build_base(None, true);
        // Never hydrate SQLite messages/drafts before credentials verify the
        // optimistic boot snapshot's (server origin, user_id); `restore_saved_session_if_any`
        // performs verified local hydration immediately after Keychain confirmation.
        live_api::restore_saved_session_if_any(s);
        s
    }
    pub fn init_with_fixture(scenario: Option<&str>) -> Self { scenario.map_or_else(Self::init_live, |sc| Self::build_base(Some(sc), false)) }
    pub fn markdown_content_key(body: &str) -> (u64, u64) {
        let mut h1 = std::collections::hash_map::DefaultHasher::new();
        body.hash(&mut h1);
        let mut h2: u64 = 0xcbf29ce484222325 ^ (body.len() as u64);
        for &b in body.as_bytes() {
            h2 ^= b as u64;
            h2 = h2.wrapping_mul(0x100000001b3);
        }
        (h1.finish(), h2)
    }
    pub fn markdown_cache_key(_id: Uuid, body: &str) -> (u64, u64) { Self::markdown_content_key(body) }
    pub fn is_live_connected(self) -> bool {
        self.live_mode.get()
            && self.access_token.with(Option::is_some)
            && self.session_identity_verified.get()
    }
    pub fn is_live_connected_untracked(self) -> bool {
        self.live_mode.get_untracked()
            && self.access_token.with_untracked(Option::is_some)
            && self.session_identity_verified.get_untracked()
    }
    // Returns `true` when in live server mode while the session access token or
    // server `/v1/me` identity has not yet been verified. In this state mutations
    // must never pretend to be offline-fixture sends, clear drafts, or send
    // unverified-view requests against a newly refreshed token.
    pub fn is_live_restoring_untracked(self) -> bool {
        self.live_mode.get_untracked()
            && (self.access_token.with_untracked(Option::is_none)
                || !self.session_identity_verified.get_untracked())
    }
    // Returns `true` when the live app still needs session restore / `/v1/me`
    // identity confirmation (including when a token was refreshed but `/v1/me`
    // transiently failed before WS started).
    pub fn needs_session_restore_untracked(self) -> bool {
        self.live_mode.get_untracked()
            && matches!(
                self.auth_stage.get_untracked(),
                AuthStage::Restoring | AuthStage::Authenticated
            )
            && (self.access_token.with_untracked(Option::is_none)
                || !self.session_identity_verified.get_untracked())
    }
    pub fn os_network_online(self) -> bool {
        current_os_network().online()
    }
    pub fn os_cellular_restricted(self) -> bool {
        let net = current_os_network();
        net.cellular_data == nsh_core::platform::CellularData::Restricted
            && !matches!(
                net.kind,
                nsh_core::platform::NetworkKind::Wifi | nsh_core::platform::NetworkKind::Wired
            )
    }
    pub fn arm_connection_grace_window(self, duration_ms: u64) {
        if !self.live_mode.get_untracked() || self.ws_connected.get_untracked() {
            return;
        }
        let next_gen = self.connection_grace_gen.with(|g| {
            *g = g.wrapping_add(1);
            *g
        });
        if duration_ms == 0 {
            self.connection_grace_active.set(false);
            return;
        }
        self.connection_grace_active.set(true);
        crate::live_api::spawn_app(async move {
            nsh_core::prelude::timer(std::time::Duration::from_millis(duration_ms)).await;
            let still_same = self
                .connection_grace_gen
                .try_with(|g| *g == next_gen)
                .unwrap_or(false);
            if still_same {
                self.connection_grace_active.set(false);
            }
        });
    }
    pub fn clear_connection_grace_window(self) {
        self.connection_grace_gen.with(|g| *g = g.wrapping_add(1));
        self.connection_grace_active.set(false);
    }
    // Arms a delayed (`600ms`) reconnect-sync indicator so fast catch-ups never flicker,
    // while slow catch-ups surface a calm `"Syncing…"` cue (with a 12s auto-clear ceiling).
    pub fn begin_reconnect_sync_indicator(self) -> u64 {
        if !self.live_mode.get_untracked() || !self.ws_connected.get_untracked() {
            return 0;
        }
        let next_gen = self.ws_syncing_gen.with(|g| {
            *g = g.wrapping_add(1);
            if *g == 0 {
                *g = 1;
            }
            *g
        });
        self.ws_syncing_visible.set(false);
        crate::live_api::spawn_app(async move {
            nsh_core::prelude::timer(std::time::Duration::from_millis(600)).await;
            let still_active = self
                .ws_syncing_gen
                .try_with(|g| *g == next_gen)
                .unwrap_or(false);
            if !still_active || !self.ws_connected.get_untracked() {
                return;
            }
            self.ws_syncing_visible.set(true);
            nsh_core::prelude::timer(std::time::Duration::from_millis(12_000)).await;
            let still_same = self
                .ws_syncing_gen
                .try_with(|g| *g == next_gen)
                .unwrap_or(false);
            if still_same {
                self.ws_syncing_visible.set(false);
            }
        });
        next_gen
    }
    pub fn end_reconnect_sync_indicator(self, sync_gen: u64) {
        let should_clear = sync_gen == 0
            || self
                .ws_syncing_gen
                .try_with(|g| *g == sync_gen)
                .unwrap_or(false);
        if should_clear {
            self.ws_syncing_gen.with(|g| *g = g.wrapping_add(1));
            self.ws_syncing_visible.set(false);
        }
    }
    pub fn connection_ui_state(self) -> ConnectionUiState {
        if !self.live_mode.get() {
            return ConnectionUiState::Online;
        }
        // OS explicitly reports no network route (`NetworkKind::None`) or iOS restricted cellular:
        // surface Offline immediately with 0ms delay even before TCP/WS heartbeat detects drop.
        if !self.os_network_online() || self.os_cellular_restricted() {
            return ConnectionUiState::Offline;
        }
        if self.ws_connected.get() {
            return if self.ws_syncing_visible.get() {
                ConnectionUiState::SyncingVisible
            } else {
                ConnectionUiState::Online
            };
        }
        let connecting = self.ws_connecting.get()
            || self.session_restoring.get()
            || self.session_restore_backoff_pending.get();
        let fails = self.ws_consecutive_failures.get();
        if connecting && fails < 2 {
            if self.connection_grace_active.get() {
                ConnectionUiState::ConnectingQuiet
            } else {
                ConnectionUiState::ConnectingVisible
            }
        } else {
            ConnectionUiState::Offline
        }
    }
    pub fn is_connection_online(self) -> bool {
        matches!(
            self.connection_ui_state(),
            ConnectionUiState::Online
                | ConnectionUiState::ConnectingQuiet
                | ConnectionUiState::SyncingVisible
        )
    }
    pub(crate) fn toast_restoring_or_offline(self) {
        if !self.os_network_online() || self.os_cellular_restricted() {
            self.toast_warn("errOfflineCached");
        } else if self.is_live_restoring_untracked() {
            self.toast_info("errConnectingServer");
        } else {
            self.toast_warn("errOfflineCached");
        }
    }
    pub fn tr(self, key: &str) -> String { oarchat_i18n::t(self.locale.get(), key).to_string() }
    pub fn t(self, key: &'static str) -> &'static str { oarchat_i18n::t_static(self.locale.get(), key) }
    pub fn tr_args(self, key: &str, args: &[(&str, &str)]) -> String { oarchat_i18n::t_args(self.locale.get(), key, args) }
    pub fn tr_plural(self, key: &str, count: i64, extra_args: &[(&str, &str)]) -> String { oarchat_i18n::t_plural(self.locale.get(), key, count, extra_args) }
    pub fn format_date_group(self, dt: DateTime<Utc>) -> String { format_date_divider(self.locale.get(), dt, Utc::now()) }
    pub(crate) fn toast_ok(self, key: &str) { self.show_toast(self.tr(key), OpsToastTone::Success); }
    pub(crate) fn toast_info(self, key: &str) { self.show_toast(self.tr(key), OpsToastTone::Info); }
    pub(crate) fn toast_warn(self, key: &str) { self.show_toast(self.tr(key), OpsToastTone::Warning); }
    pub(crate) fn toast_err(self, key: &str) { self.show_toast(self.tr(key), OpsToastTone::Error); }
    pub fn open_invite_workspace(self) { set_defaults!(self.invite_email_banner, self.invite_link_error, self.invite_show_link_options); self.overlay.set(Some(ActiveOverlay::InviteWorkspace)); if self.is_live_connected() { live_api::fetch_workspace_invites(self); } }
    pub fn normalized_user_title(self) -> Option<String> {
        let raw = self.current_user_title.get();
        let t = raw.trim();
        let unset = self.t("settingsAccountTitleUnset");
        (!t.is_empty() && t != unset).then(|| t.to_string())
    }
    pub fn normalized_user_title_untracked(self) -> Option<String> {
        let raw = self.current_user_title.get_untracked();
        let t = raw.trim();
        let unset = oarchat_i18n::t(self.locale.get_untracked(), "settingsAccountTitleUnset");
        (!t.is_empty() && t != unset).then(|| t.to_string())
    }
    pub fn active_user_status(self) -> Option<(String, String, Option<DateTime<Utc>>)> {
        let exp = self.current_user_status_expires_at.get();
        if exp.is_some_and(|e| e <= Utc::now()) { return None; }
        let raw = self.current_user_status.get();
        let em = self.current_user_status_emoji.get();
        let tx = self.current_user_status_text.get();
        let expected = match (em.is_empty(), tx.is_empty()) {
            (true, true) => String::new(),
            (false, true) => em.clone(),
            (true, false) => tx.clone(),
            (false, false) => format!("{em} {tx}"),
        };
        if expected == raw.trim() {
            return (!em.is_empty() || !tx.is_empty()).then_some((em, tx, exp));
        }
        let (em, tx) = split_custom_status(&raw)?;
        (!em.is_empty() || !tx.is_empty()).then_some((em, tx, exp))
    }
    pub fn active_user_status_untracked(self) -> Option<(String, String, Option<DateTime<Utc>>)> {
        let exp = self.current_user_status_expires_at.get_untracked();
        if exp.is_some_and(|e| e <= Utc::now()) { return None; }
        let raw = self.current_user_status.get_untracked();
        let em = self.current_user_status_emoji.get_untracked();
        let tx = self.current_user_status_text.get_untracked();
        let expected = match (em.is_empty(), tx.is_empty()) {
            (true, true) => String::new(),
            (false, true) => em.clone(),
            (true, false) => tx.clone(),
            (false, false) => format!("{em} {tx}"),
        };
        if expected == raw.trim() {
            return (!em.is_empty() || !tx.is_empty()).then_some((em, tx, exp));
        }
        let (em, tx) = split_custom_status(&raw)?;
        (!em.is_empty() || !tx.is_empty()).then_some((em, tx, exp))
    }
    pub(crate) fn sync_self_member_status(self, em: Option<String>, tx: Option<String>, exp: Option<DateTime<Utc>>) {
        let me_id = self.current_user_id.get_untracked();
        let me_name = self.current_user_name.get_untracked();
        update_vec_item(
            self.members,
            |m| me_id.map_or(m.display_name == me_name, |id| m.id == id),
            |m| {
                m.status_emoji = em.clone();
                m.status_text = tx.clone();
                m.status_expires_at = exp;
            },
        );
    }
    pub fn set_current_user_status_parts_local(self, emoji: String, text: String, expires_at: Option<DateTime<Utc>>) {
        let em = emoji.trim().to_string();
        let tx = text.trim().to_string();
        let expired = expires_at.is_some_and(|dt| dt <= Utc::now());
        if expired || (em.is_empty() && tx.is_empty()) {
            self.expire_current_user_status();
            return;
        }
        let combined = match (em.is_empty(), tx.is_empty()) {
            (true, true) => String::new(),
            (false, true) => em.clone(),
            (true, false) => tx.clone(),
            (false, false) => format!("{em} {tx}"),
        };
        let unchanged = self.current_user_status_emoji.with_untracked(|v| *v == em)
            && self.current_user_status_text.with_untracked(|v| *v == tx)
            && self.current_user_status.with_untracked(|v| *v == combined)
            && self.current_user_status_expires_at.get_untracked() == expires_at;
        if unchanged {
            return;
        }
        let em_opt = (!em.is_empty()).then(|| em.clone());
        let tx_opt = (!tx.is_empty()).then(|| tx.clone());
        batch(|| {
            self.current_user_status_emoji.set(em);
            self.current_user_status_text.set(tx);
            self.current_user_status.set(combined);
            self.current_user_status_expires_at.set(expires_at);
            self.sync_self_member_status(em_opt, tx_opt, expires_at);
        });
        crate::live_api_ext::arm_status_expiry_timer(self, expires_at);
    }
    pub fn set_current_user_status_local(self, combined: String, expires_at: Option<DateTime<Utc>>) {
        let expired = expires_at.is_some_and(|dt| dt <= Utc::now());
        if expired || combined.trim().is_empty() {
            self.expire_current_user_status();
            return;
        }
        let (em, tx) = split_custom_status(&combined).unwrap_or_default();
        self.set_current_user_status_parts_local(em, tx, expires_at);
    }
    pub fn expire_current_user_status(self) {
        let already_empty = self.current_user_status_emoji.with_untracked(String::is_empty)
            && self.current_user_status_text.with_untracked(String::is_empty)
            && self.current_user_status.with_untracked(String::is_empty)
            && self.current_user_status_expires_at.get_untracked().is_none();
        if already_empty {
            return;
        }
        self.status_timer_gen.with(|g| *g = g.wrapping_add(1));
        batch(|| {
            self.current_user_status_emoji.set(String::new());
            self.current_user_status_text.set(String::new());
            self.current_user_status.set(String::new());
            self.current_user_status_expires_at.set(None);
            self.sync_self_member_status(None, None, None);
        });
    }
    pub fn has_custom_avatar(self) -> bool {
        self.current_user_avatar_url.with(|u| u.as_deref().is_some_and(|s| !s.trim().is_empty()))
    }
    pub fn has_custom_avatar_untracked(self) -> bool {
        self.current_user_avatar_url
            .with_untracked(|u| u.as_deref().is_some_and(|s| !s.trim().is_empty()))
    }
    pub fn open_edit_profile_name(self) {
        batch(|| {
            set_defaults!(self.profile_edit_busy, self.profile_edit_error);
            self.profile_edit_input.set(self.current_user_name.get_untracked());
            self.overlay.set(Some(ActiveOverlay::EditProfileName));
        });
    }
    pub fn open_edit_profile_title(self) {
        batch(|| {
            set_defaults!(self.profile_edit_busy, self.profile_edit_error);
            self.profile_edit_input.set(self.normalized_user_title_untracked().unwrap_or_default());
            self.overlay.set(Some(ActiveOverlay::EditProfileTitle));
        });
    }
    pub fn open_custom_status_editor(self) {
        let active = self.active_user_status_untracked();
        batch(|| {
            set_defaults!(self.status_editor_busy, self.status_editor_error, self.emoji_picker_for_status);
            match active {
                Some((em, tx, exp)) => {
                    self.status_draft_emoji.set(em);
                    self.status_draft_text.set(tx);
                    self.status_draft_existing_expiry.set(exp);
                    self.status_draft_expiry_key.set(if exp.is_some() { "keep".into() } else { "never".into() });
                }
                None => {
                    set_defaults!(self.status_draft_emoji, self.status_draft_text, self.status_draft_existing_expiry);
                    self.status_draft_expiry_key.set("never".into());
                }
            }
            self.overlay.set(Some(ActiveOverlay::CustomStatusSheet));
        });
    }
    pub fn open_avatar_picker(self) {
        let initial_preset = self
            .current_avatar_preset
            .get_untracked()
            .filter(|id| oarchat_theme::preset_avatar_by_id(id).is_some())
            .unwrap_or_else(|| oarchat_theme::PRESET_AVATARS[0].id.to_string());
        batch(|| {
            self.set_avatar_crop_preview_uri(None);
            set_defaults!(
                self.avatar_crop_bytes, self.avatar_crop_dims, self.avatar_crop_pan_x, self.avatar_crop_pan_y,
                self.avatar_crop_rotation_turns, self.avatar_crop_busy, self.avatar_crop_error,
                self.avatar_picker_busy, self.avatar_picker_error,
            );
            self.avatar_crop_zoom.set(1.0);
            self.avatar_picker_selected_id.set(initial_preset);
            self.overlay.set(Some(ActiveOverlay::AvatarCrop));
        });
    }
    pub fn open_own_avatar_full_preview(self) {
        let raw = self.current_user_avatar_url.get_untracked();
        let file_id = parse_avatar_file_id(raw.as_deref());
        let resolved = self.resolved_avatar_shared_untracked(raw.as_deref());
        let name = self.current_user_name.get_untracked();
        let title = if name.trim().is_empty() { "avatar.png".to_string() } else { format!("{}.png", name.trim()) };
        if let Some(fid) = file_id && self.is_live_connected_untracked() {
            live_api::resolve_file_media_url(self, fid, "original", "image/png");
        }
        batch(|| {
            self.lightbox_zoom.set(Default::default());
            self.lightbox_rotation_deg.set(0);
            self.overlay.set(Some(ActiveOverlay::ImageLightbox {
                file_id,
                title,
                url: resolved,
                size_bytes: 0,
                width: None,
                height: None,
                gallery: Vec::new(),
                index: 0,
                origin: None,
            }));
        });
    }
    pub fn open_verify_email_dialog(self, reopen_change_password: bool) {
        batch(|| {
            set_defaults!(self.email_verify_busy, self.email_verify_feedback);
            self.reopen_change_password_after_verify.set(reopen_change_password);
            self.overlay.set(Some(ActiveOverlay::VerifyEmail));
        });
    }
    pub fn open_change_password_dialog(self) {
        batch(|| {
            set_defaults!(
                self.password_busy, self.password_sending_code, self.password_error,
                self.password_info, self.password_confirm_input, self.reopen_change_password_after_verify,
            );
            self.overlay.set(Some(ActiveOverlay::ChangePassword));
        });
    }
    pub fn open_manage_sessions_dialog(self) {
        batch(|| {
            set_defaults!(self.sessions_error);
            self.overlay.set(Some(ActiveOverlay::ManageSessions));
        });
        if self.is_live_connected_untracked() {
            live_api::fetch_active_sessions(self);
        }
    }
    pub fn open_rename_workspace_dialog(self) {
        let wid = self.active_workspace_id.get_untracked();
        let cur_name = self
            .workspaces
            .with_untracked(|ws| ws.iter().find(|w| w.id == wid).map(|w| w.name.clone()))
            .unwrap_or_default();
        batch(|| {
            set_defaults!(self.rename_workspace_busy, self.rename_workspace_error);
            self.rename_workspace_input.set(cur_name);
            self.overlay.set(Some(ActiveOverlay::WorkspaceRename));
        });
    }
    pub fn record_channel_notify_level(self, channel_id: Uuid, level: String, is_dm: bool) {
        if channel_id.is_nil() {
            return;
        }
        let is_muted = matches!(level.as_str(), "none" | "mute" | "muted");
        self.channel_notify_levels.with(|m| {
            m.insert(channel_id, (level, is_dm));
        });
        if is_muted
            && self
                .external_channel_unread_counts
                .with_untracked(|ext| ext.contains_key(&channel_id))
        {
            self.external_channel_unread_counts.update(|ext| {
                ext.remove(&channel_id);
            });
        }
    }
    pub fn record_channels_notify_levels(self, channels: &[ChannelItem]) {
        if channels.is_empty() {
            return;
        }
        self.channel_notify_levels.with(|m| {
            for c in channels {
                m.insert(c.id, (c.notify_level.clone(), c.is_direct()));
            }
        });
    }
    pub fn trigger_haptic(self, kind: nsh_core::Haptic) { if self.viewport.get_untracked().is_touch || cfg!(any(target_os = "ios", target_os = "android")) { nsh_core::prelude::haptic(kind); } }
    pub fn dismiss_toast(self) { self.toast_generation.set(self.toast_generation.get().wrapping_add(1)); self.toast.set(None); }
    pub fn current_workspace_generation(self) -> u64 { self.workspace_generation.get() }
    pub fn current_workspace_generation_untracked(self) -> u64 { self.workspace_generation.get() }
    pub fn bump_workspace_generation(self) -> u64 { self.workspace_generation.with(|g| { *g = g.wrapping_add(1); *g }) }
    pub fn current_cache_generation(self) -> u64 { self.cache_generation.get() }
    pub fn bump_cache_generation(self) -> u64 { self.cache_generation.with(|g| { *g = g.wrapping_add(1); *g }) }
    pub fn watch_user_online(self, uid: Uuid) -> bool { let init = self.online_user_ids.with_untracked(|s| s.contains(&uid)); watch_per_key(self.online_watchers, uid, init) }
    pub fn is_user_online_untracked(self, uid: Uuid) -> bool { self.online_user_ids.with_untracked(|s| s.contains(&uid)) }
    pub fn set_user_online(self, uid: Uuid, online: bool) { self.set_users_online_batch(&[(uid, online)]); }
    pub fn sync_members_with_presence(self, members: Vec<MemberItem>) { let next = members.iter().filter(|m| m.online).map(|m| m.id).collect(); batch(|| { self.members.set(members); self.replace_online_users(next); }); }
    pub fn set_avatar_crop_preview_uri(self, next: Option<SharedString>) { if let Some(prev) = self.avatar_crop_preview_uri.get_untracked() && next.as_ref() != Some(&prev) { revoke_blob_url_if_needed(prev.as_str()); } self.avatar_crop_preview_uri.set(next); }
    fn toggle_bounded_set(sig: Signal<HashSet<String>>, key: String) { sig.update(|set| { if !set.remove(&key) { if set.len() >= MAX_EPHEMERAL_UI_SET { set.clear(); } set.insert(key); } }); }
    pub fn toggle_code_block_wrap(self, key: String) { Self::toggle_bounded_set(self.code_block_wrap_ids, key); }
    pub fn toggle_code_block_expanded(self, key: String) { Self::toggle_bounded_set(self.code_block_expanded_ids, key); }
    pub fn toggle_details_expanded(self, key: String) { Self::toggle_bounded_set(self.details_expanded_ids, key); }
    pub fn toggle_spoiler_revealed(self, key: String) { Self::toggle_bounded_set(self.revealed_spoiler_ids, key); }
    pub fn toggle_link_preview_collapsed(self, key: String) { Self::toggle_bounded_set(self.collapsed_link_previews, key); }
    pub fn toggle_long_message_expanded(self, msg_id: Uuid) {
        self.expanded_long_messages.update(|set| {
            if !set.remove(&msg_id) {
                if set.len() >= MAX_EPHEMERAL_UI_SET {
                    set.clear();
                }
                set.insert(msg_id);
            }
        });
    }
    pub fn effective_max_message_chars(self) -> usize {
        self.max_message_chars.get().clamp(200, 100_000)
    }
    pub fn effective_max_message_chars_untracked(self) -> usize {
        self.max_message_chars.get_untracked().clamp(200, 100_000)
    }
    pub fn effective_max_draft_chars_untracked(self) -> usize {
        self.max_draft_chars.get_untracked().clamp(200, 100_000)
    }
    pub fn apply_messaging_limits(self, limits: &oarchat_protocol::models::ClientMessagingLimitsDto) {
        let msg_max = limits.max_message_chars.clamp(200, 100_000);
        let draft_max = limits.max_draft_chars.clamp(200, 100_000);
        batch(|| {
            if self.max_message_chars.get_untracked() != msg_max {
                self.max_message_chars.set(msg_max);
            }
            if self.max_draft_chars.get_untracked() != draft_max {
                self.max_draft_chars.set(draft_max);
            }
        });
    }
    pub fn cache_inline_snippet_preview(self, file_id: Uuid, raw: &str) {
        let (preview, _) = extract_snippet_preview_lines(raw, 5);
        if preview.trim().is_empty() {
            return;
        }
        self.inline_snippet_previews.update(|m| {
            if m.len() >= 128 && !m.contains_key(&file_id) {
                m.clear();
            }
            m.insert(file_id, preview);
        });
    }
    pub fn cache_local_snippet_body(self, file_id: Uuid, raw: String) {
        if raw.len() > 2 * 1024 * 1024 {
            return;
        }
        self.local_snippet_bodies.with(|m| {
            if m.len() >= 16 && !m.contains_key(&file_id) {
                m.clear();
            }
            m.insert(file_id, raw);
        });
    }
    pub fn insert_resolved_file_url_with_bytes(self, file_id: Uuid, variant: MediaVariant, url: SharedString, backing_bytes: usize) { let est = backing_bytes.max(url.len()).max(64); self.resolved_file_urls.insert_with_evict((file_id, variant), url, est, |old| revoke_blob_url_if_needed(old.as_str())); }
    pub fn insert_resolved_file_url(self, file_id: Uuid, variant: MediaVariant, url: SharedString) { let est = url.len().max(64); self.insert_resolved_file_url_with_bytes(file_id, variant, url, est); }
    pub fn insert_resolved_avatar_url_with_bytes(self, file_id: Uuid, url: SharedString, backing_bytes: usize) { let est = backing_bytes.max(url.len()).max(64); self.resolved_avatar_urls.insert_with_evict(file_id, url, est, |old| revoke_blob_url_if_needed(old.as_str())); }
    pub fn evict_resolved_file_url(self, file_id: Uuid, variant: Option<MediaVariant>) {
        self.resolved_file_urls.retain_with(
            |(fid, v), _| *fid != file_id || variant.is_some_and(|tv| *v != tv),
            |u| revoke_blob_url_if_needed(u.as_str()),
        );
        self.direct_url_expiries.with(|m| {
            m.retain(|(fid, v), _| *fid != file_id || variant.is_some_and(|tv| *v != tv));
        });
    }
    pub fn evict_resolved_avatar_url(self, file_id: Uuid) {
        self.resolved_avatar_urls.retain_with(
            |fid, _| *fid != file_id,
            |u| revoke_blob_url_if_needed(u.as_str()),
        );
        self.evict_resolved_file_url(file_id, None);
        self.file_url_negative_cache.with(|c| {
            c.remove(&(file_id, MediaVariant::Thumbnail));
            c.remove(&(file_id, MediaVariant::Original));
        });
    }
    pub fn clear_media_negative_cache(self) {
        self.file_url_negative_cache.with(TtlKeySet::clear);
        self.avatar_auto_retry_counts.with(HashMap::clear);
        self.avatar_retry_timer_armed.replace(false);
    }
    pub fn bump_media_retry_epoch(self) {
        self.media_retry_epoch
            .set(self.media_retry_epoch.get_untracked().wrapping_add(1));
    }
    pub fn insert_thumbhash_src(self, file_id: Uuid, src: ImageSrc) { self.thumbhash_srcs.insert(file_id, src, 4096); }
    pub fn insert_thumbhash_batch(self, entries: Vec<(Uuid, ImageSrc)>) { self.thumbhash_srcs.insert_batch(entries.into_iter().map(|(id, s)| (id, s, 4096)).collect()); }
    pub fn insert_media_dimensions(self, file_id: Uuid, width: u32, height: u32) {
        if width > 0 && height > 0 {
            self.resolved_media_dimensions.insert(file_id, (width, height), 16);
        }
    }
    pub fn mark_video_poster_settled(self, file_id: Uuid) {
        self.video_poster_settled.insert(file_id, true, 16);
    }
    pub fn clear_video_poster_settled(self, file_id: Uuid) {
        self.video_poster_settled.retain_with(|fid, _| *fid != file_id, |_| {});
    }

    fn effective_max_upload_bytes_from_billing(
        billing: Option<&WorkspaceBillingState>,
    ) -> u64 {
        billing
            .map(|b| b.usage.max_upload_bytes)
            .filter(|&v| v > 0)
            .map(|v| (v as u64).clamp(1024, MAX_SERVER_CONFIGURED_UPLOAD_BYTES))
            .unwrap_or(MAX_UPLOAD_BYTES)
    }

    // Reactive effective single-file upload limit for the active workspace plan.
    // Falls back to `MAX_UPLOAD_BYTES` (500 MB) only when billing metadata has not loaded.
    pub fn effective_max_upload_bytes(self) -> u64 {
        self.workspace_billing
            .with(|b| Self::effective_max_upload_bytes_from_billing(b.as_ref()))
    }

    // Non-reactive effective single-file upload limit for the active workspace plan.
    pub fn effective_max_upload_bytes_untracked(self) -> u64 {
        self.workspace_billing
            .with_untracked(|b| Self::effective_max_upload_bytes_from_billing(b.as_ref()))
    }

    // Effective single-image ceiling for End-to-End Encrypted Notebook uploads:
    // bounded by both the Notebook 50 MB blob ceiling and the workspace plan single-file limit.
    pub fn effective_notebook_image_max_bytes_untracked(self) -> u64 {
        (crate::notebook_api::MAX_NOTEBOOK_IMAGE_BYTES as u64)
            .min(self.effective_max_upload_bytes_untracked())
    }

    // Total bytes currently in flight across active AND stashed main & thread composer
    // upload queues (mirrors server-side pending-upload quota reservation).
    pub fn in_flight_reserved_upload_bytes_untracked(self) -> u64 {
        let sum_slice = |items: &[ComposerUploadItem]| -> u64 {
            items
                .iter()
                .filter(|u| u.phase != ComposerUploadPhase::Failed)
                .fold(0u64, |acc, u| acc.saturating_add(u.size_bytes))
        };
        let sum_active = |sig: Signal<Vec<ComposerUploadItem>>| -> u64 {
            sig.with_untracked(|items| sum_slice(items))
        };
        let sum_stashed = |map_sig: Signal<HashMap<Uuid, ChannelAttachmentDraft>>| -> u64 {
            map_sig.with_untracked(|m| {
                m.values()
                    .fold(0u64, |acc, d| acc.saturating_add(sum_slice(&d.upload_items)))
            })
        };
        sum_active(self.upload_items_signal(ComposerScope::Main))
            .saturating_add(sum_active(self.upload_items_signal(ComposerScope::Thread)))
            .saturating_add(sum_stashed(self.channel_attachment_drafts))
            .saturating_add(sum_stashed(self.thread_attachment_drafts))
    }

    // Returns whether the active workspace is currently frozen in read-only lifecycle state.
    pub fn is_workspace_read_only_frozen_untracked(self) -> bool {
        self.workspace_billing.with_untracked(|b| {
            b.as_ref()
                .is_some_and(|dto| dto.lifecycle_status == "read_only_frozen")
        })
    }

    // Captures the active workspace's live storage & plan upload quota snapshot.
    pub fn workspace_storage_quota_snapshot_untracked(self) -> Option<WorkspaceStorageSnapshot> {
        let reserved_bytes = self.in_flight_reserved_upload_bytes_untracked();
        self.workspace_billing.with_untracked(|b| {
            let dto = b.as_ref()?;
            let max_upload_bytes = Self::effective_max_upload_bytes_from_billing(Some(dto));
            let quota_bytes = dto.usage.storage_quota_bytes.max(0) as u64;
            let raw_used = dto.usage.storage_used_bytes.max(0) as u64;
            let used_bytes = raw_used.saturating_add(reserved_bytes);
            let remaining_bytes = quota_bytes.saturating_sub(used_bytes);
            let next_upgrade_max_file_bytes = if dto.self_hosted_unrestricted {
                None
            } else {
                dto.offers
                    .iter()
                    .filter_map(|o| o.max_file_mb)
                    .filter(|&mb| mb > 0)
                    .map(|mb| (mb as u64).saturating_mul(1024 * 1024))
                    .filter(|&b| b > max_upload_bytes)
                    .max()
            };
            let tier = if !dto.raw_plan_tier.trim().is_empty() {
                dto.raw_plan_tier.clone()
            } else {
                dto.plan_tier.clone()
            };
            Some(WorkspaceStorageSnapshot {
                used_bytes,
                reserved_bytes,
                quota_bytes,
                remaining_bytes,
                max_upload_bytes,
                is_frozen: dto.lifecycle_status == "read_only_frozen",
                plan_tier: tier,
                next_upgrade_max_file_bytes,
                can_manage_billing: dto.can_manage_billing,
                self_hosted_unrestricted: dto.self_hosted_unrestricted,
                billing_enabled: dto.billing_enabled,
            })
        })
    }

    // Marks a staged composer attachment file ID as fulfilled via server-side instant reuse.
    pub fn mark_instant_reused_file(self, file_id: Uuid) {
        self.instant_reused_file_ids.update(|s| {
            s.insert(file_id);
        });
    }

    // Removes a file ID from the staged instant-reuse indicator set (after discard or send).
    pub fn unmark_instant_reused_file(self, file_id: Uuid) {
        if self.instant_reused_file_ids.with_untracked(|s| s.contains(&file_id)) {
            self.instant_reused_file_ids.update(|s| {
                s.remove(&file_id);
            });
        }
    }

    // Returns whether a currently staged attachment file ID completed via instant reuse.
    pub fn is_instant_reused_file(self, file_id: Uuid) -> bool {
        self.instant_reused_file_ids.with(|s| s.contains(&file_id))
    }

    // Records a committed `(workspace_id, sha256_hex, size_bytes)` fingerprint so re-sending
    // the exact same file in this workspace can bypass tight local storage pre-checks (delta = 0).
    pub fn remember_workspace_file_hash(self, workspace_id: Uuid, checksum: &str, size_bytes: u64) {
        let cs = checksum.trim().to_ascii_lowercase();
        if workspace_id.is_nil() || cs.len() != 64 || size_bytes == 0 {
            return;
        }
        self.known_workspace_file_hashes.with(|set| {
            if set.len() >= 1024 && !set.contains(&(workspace_id, cs.clone(), size_bytes)) {
                set.clear();
                self.known_workspace_file_sizes.with(HashSet::clear);
            }
            set.insert((workspace_id, cs, size_bytes));
        });
        self.known_workspace_file_sizes.with(|sizes| {
            sizes.insert((workspace_id, size_bytes));
        });
    }

    // Fast O(1) size pre-filter + SHA-256 verification checking whether `bytes` matches an
    // already-known file in `workspace_id` that will instant-reuse with zero storage delta.
    pub fn has_known_workspace_file_size(self, workspace_id: Uuid, sz: u64) -> bool {
        if workspace_id.is_nil() || sz == 0 {
            return false;
        }
        self.known_workspace_file_sizes
            .with(|sizes| sizes.contains(&(workspace_id, sz)))
    }

    pub fn is_known_workspace_file_bytes(self, workspace_id: Uuid, bytes: &[u8]) -> bool {
        let sz = bytes.len() as u64;
        if workspace_id.is_nil() || sz == 0 {
            return false;
        }
        let size_hit = self
            .known_workspace_file_sizes
            .with(|sizes| sizes.contains(&(workspace_id, sz)));
        if !size_hit {
            return false;
        }
        let cs = crate::media::sha256_hex(bytes);
        self.known_workspace_file_hashes
            .with(|set| set.contains(&(workspace_id, cs, sz)))
    }

    // Optimistically adjusts cached workspace storage usage after an upload succeeds
    // (`delta > 0`) or a file is deleted (`delta < 0`) so back-to-back pre-upload checks
    // stay accurate immediately without waiting for a manual billing refresh.
    pub fn adjust_local_storage_used_bytes(self, delta: i64) {
        if delta == 0 {
            return;
        }
        let updated = self.workspace_billing.with_untracked(|cur| {
            let dto = cur.as_ref()?;
            let mut next = (**dto).clone();
            next.usage.storage_used_bytes =
                next.usage.storage_used_bytes.saturating_add(delta).max(0);
            Some(next)
        });
        if let Some(next_dto) = updated {
            let ws_id = next_dto.workspace_id;
            let used_mb = (next_dto.usage.storage_used_bytes.max(0) as u64) / (1024 * 1024);
            batch(|| {
                self.workspace_billing.set(Some(next_dto.clone().into()));
                self.billing_summary.update(|s| s.storage_used_mb = used_mb);
            });
            crate::local_cache::cache_workspace_billing(ws_id, next_dto);
        }
    }

    // Opens the structured Quiet Precision upload-quota rejection dialog before any
    // blocked file bytes are transmitted.
    pub fn present_upload_quota_blocked(
        self,
        source: UploadQuotaSource,
        primary_reason: UploadQuotaBlockReason,
        rejected_files: Vec<RejectedUploadFile>,
        accepted_count: usize,
        limit_bytes: u64,
        required_bytes: Option<u64>,
    ) {
        let snap = self.workspace_storage_quota_snapshot_untracked();
        let state = UploadQuotaBlockState {
            source,
            primary_reason,
            rejected_files,
            accepted_count,
            limit_bytes: limit_bytes.max(1024),
            required_bytes,
            storage_used_bytes: snap.as_ref().map(|s| s.used_bytes),
            storage_quota_bytes: snap
                .as_ref()
                .filter(|s| s.quota_bytes > 0)
                .map(|s| s.quota_bytes),
            remaining_storage_bytes: snap
                .as_ref()
                .filter(|s| s.quota_bytes > 0)
                .map(|s| s.remaining_bytes),
            plan_tier: snap.as_ref().map(|s| s.plan_tier.clone()),
            next_upgrade_max_file_bytes: snap
                .as_ref()
                .and_then(|s| s.next_upgrade_max_file_bytes),
            can_manage_billing: snap.as_ref().is_some_and(|s| s.can_manage_billing),
            self_hosted_unrestricted: snap
                .as_ref()
                .is_some_and(|s| s.self_hosted_unrestricted),
            billing_enabled: snap.as_ref().is_some_and(|s| s.billing_enabled),
        };
        self.trigger_haptic(nsh_core::Haptic::Notification(
            nsh_core::HapticNotification::Warning,
        ));
        self.overlay
            .set(Some(ActiveOverlay::UploadQuotaBlocked(Box::new(state))));
    }
    pub fn is_file_uploaded_by_current_user_untracked(self, file_id: Uuid) -> bool {
        let Some(me_uid) = self.effective_current_user_id_untracked() else {
            return false;
        };
        if self.workspace_files.with_untracked(|fs| {
            fs.iter()
                .any(|f| f.id == file_id && f.uploader_id == Some(me_uid))
        }) {
            return true;
        }
        [
            self.messages,
            self.threads_list,
            self.pinned_items,
            self.saved_items,
            self.later_items,
            self.mentions_list,
        ]
        .into_iter()
        .any(|sig| {
            sig.with_untracked(|ms| {
                ms.iter().any(|m| {
                    m.sender_id == Some(me_uid) && m.attachments.iter().any(|a| a.id == file_id)
                })
            })
        })
    }
    pub fn insert_parsed_markdown_batch(self, entries: Vec<((u64, u64), CachedMarkdownEntry)>) { self.parsed_markdown_cache.insert_batch(entries.into_iter().map(|(k, v)| (k, v, 1)).collect()); }
    pub fn insert_link_preview(self, preview: LinkPreviewItem) { self.insert_link_preview_with_bytes(preview, 0); }
    pub fn resolved_avatar_shared(self, raw: Option<&str>) -> Option<SharedString> {
        let src = raw?;
        parse_avatar_file_id(Some(src)).map_or_else(
            || Some(SharedString::from(src.to_string())),
            |fid| {
                let hit = self
                    .resolved_avatar_urls
                    .watch(fid)
                    .or_else(|| self.resolved_file_urls.watch((fid, MediaVariant::Original)))
                    .or_else(|| self.resolved_file_urls.watch((fid, MediaVariant::Thumbnail)));
                if hit.is_none() {
                    // Subscribe to auth-verification & retry ticks ONLY while unresolved so
                    // already-loaded avatars incur zero extra reactive updates.
                    let _ = self.session_identity_verified.get();
                    let _ = self.media_retry_epoch.get();
                    live_api::resolve_avatar_media_url(self, fid);
                }
                hit
            },
        )
    }
    pub fn resolved_avatar_shared_untracked(self, raw: Option<&str>) -> Option<SharedString> {
        let src = raw?;
        parse_avatar_file_id(Some(src)).map_or_else(
            || Some(SharedString::from(src.to_string())),
            |fid| {
                self.resolved_avatar_urls
                    .get_untracked(&fid)
                    .or_else(|| self.resolved_file_urls.get_untracked(&(fid, MediaVariant::Original)))
                    .or_else(|| self.resolved_file_urls.get_untracked(&(fid, MediaVariant::Thumbnail)))
            },
        )
    }
    pub fn resolved_avatar_url(self, raw: Option<&str>) -> Option<String> { self.resolved_avatar_shared(raw).map(|s| s.to_string()) }
    // Authoritative live avatar lookup for a message sender: live self/member profile
    // always supersedes stale `msg.sender_avatar_url` snapshots (including avatar removal),
    // falling back to the message snapshot only when the sender is not in the workspace roster.
    pub fn resolve_user_avatar_ref(
        self,
        sender_id: Option<Uuid>,
        sender_name: &str,
        fallback_msg_avatar: Option<&str>,
    ) -> Option<String> {
        if sender_id.is_some() && sender_id == self.current_user_id.get() {
            return self.current_user_avatar_url.get();
        }
        if let Some(live_member_av) = self
            .member_index_memo
            .with(|idx| idx.resolve(sender_id, sender_name).map(|m| m.avatar_url.clone()))
        {
            return live_member_av;
        }
        fallback_msg_avatar.map(str::to_string)
    }
    pub fn resolve_user_avatar_ref_untracked(
        self,
        sender_id: Option<Uuid>,
        sender_name: &str,
        fallback_msg_avatar: Option<&str>,
    ) -> Option<String> {
        if sender_id.is_some() && sender_id == self.current_user_id.get_untracked() {
            return self.current_user_avatar_url.get_untracked();
        }
        if let Some(live_member_av) = self
            .member_index_memo
            .with_untracked(|idx| idx.resolve(sender_id, sender_name).map(|m| m.avatar_url.clone()))
        {
            return live_member_av;
        }
        fallback_msg_avatar.map(str::to_string)
    }
    pub fn set_locale_preference(self, pref: LocalePreference) {
        self.apply_locale_preference_local(pref);
        if self.is_live_connected_untracked() {
            crate::live_api_ext::sync_preferences(self);
        }
    }
    pub fn set_locale(self, locale: Locale) {
        self.set_locale_preference(LocalePreference::from(locale));
    }
    pub fn record_recent_emoji(self, emoji: &str) {
        let canonical = canonical_memory_emoji(emoji);
        if canonical.is_empty() {
            return;
        }
        // Always ensure persisted emoji memory for the active user is hydrated before
        // mutating and persisting, so an early reaction/pick can never overwrite existing
        // on-disk history with a single-item vector.
        self.hydrate_emoji_memory_for_user(self.current_user_id.get_untracked());
        let now_ms = Utc::now().timestamp_millis();
        let ranked = self.emoji_memory_records.with(|records| {
            let max_prev = records.iter().map(|r| r.last_used_ms).max().unwrap_or(0);
            let ts = now_ms.max(max_prev.saturating_add(1));
            if let Some(existing) = records.iter_mut().find(|r| r.emoji == canonical) {
                existing.count = existing.count.saturating_add(1).min(10_000);
                existing.last_used_ms = ts;
            } else {
                records.push(EmojiMemoryRecord {
                    emoji: canonical.clone(),
                    count: 1,
                    last_used_ms: ts,
                });
            }
            if records.len() > MAX_TRACKED_EMOJI_RECORDS {
                records.sort_by(|a, b| {
                    emoji_frecency_score(b, ts)
                        .total_cmp(&emoji_frecency_score(a, ts))
                        .then_with(|| b.last_used_ms.cmp(&a.last_used_ms))
                });
                records.truncate(MAX_TRACKED_EMOJI_RECORDS);
            }
            rank_recent_emojis(records, ts)
        });
        self.recent_emojis.set(ranked);
        self.persist_emoji_memory();
        if self.is_live_connected_untracked() && self.current_user_id.get_untracked().is_some() {
            crate::live_api_ext::sync_emoji_memory(self);
        }
    }
    pub fn set_emoji_skin_tone(self, tone: String) {
        self.hydrate_emoji_memory_for_user(self.current_user_id.get_untracked());
        let valid = oarchat_i18n::emoji_catalog::SKIN_TONES.contains(&tone.as_str());
        let normalized = if valid { tone } else { String::new() };
        let now_ms = Utc::now().timestamp_millis();
        self.emoji_skin_tone_updated_ms.replace(now_ms);
        self.emoji_skin_tone_dirty.replace(true);
        self.emoji_skin_tone.set(normalized);
        self.persist_emoji_memory();
        if self.is_live_connected_untracked() && self.current_user_id.get_untracked().is_some() {
            crate::live_api_ext::sync_emoji_memory(self);
        }
    }
    pub fn quick_reaction_emojis(self, max_count: usize) -> Vec<String> {
        if max_count == 0 {
            return Vec::new();
        }
        let tone = self.emoji_skin_tone.get();
        let db = oarchat_i18n::emoji_catalog::emoji_catalog();
        self.recent_emojis.with(|recent| {
            let mut out = Vec::with_capacity(max_count);
            for raw in recent {
                if out.len() >= max_count {
                    break;
                }
                let formatted = db.apply_tone_for_glyph(raw, &tone);
                if !formatted.is_empty() && !out.contains(&formatted) {
                    out.push(formatted);
                }
            }
            for def in default_recent_emojis() {
                if out.len() >= max_count {
                    break;
                }
                let formatted = db.apply_tone_for_glyph(&def, &tone);
                if !formatted.is_empty() && !out.contains(&formatted) {
                    out.push(formatted);
                }
            }
            out
        })
    }
    pub fn dismiss_anchored_reaction_picker(self) {
        batch(|| {
            self.emoji_target_message_id.set(None);
            self.reaction_picker_anchor.set(ReactionPickerAnchor::None);
            self.emoji_search_query.set(String::new());
        });
    }
    pub fn open_link_context_menu(self, key: u64) {
        self.dismiss_anchored_reaction_picker();
        batch(|| {
            self.context_menu_message_id.set(None);
            self.context_menu_in_thread.set(false);
            self.image_context_menu_key.set(None);
            self.link_context_menu_key.set(Some(key));
            self.hover_menu_open.set(false);
        });
    }
    pub fn dismiss_link_context_menu(self) {
        self.link_context_menu_key.set(None);
    }
    fn persist_emoji_memory(self) {
        let uid = self.current_user_id.get_untracked();
        let Some(key) = emoji_memory_storage_key(uid) else {
            return;
        };
        let skin_tone = self.emoji_skin_tone.get_untracked();
        let skin_tone_updated_ms = self.emoji_skin_tone_updated_ms.with(|t| *t);
        let items = self.emoji_memory_records.with(|v| v.clone());
        let payload = PersistedEmojiMemory {
            v: 1,
            skin_tone,
            skin_tone_updated_ms,
            items,
        };
        if let Ok(json) = serde_json::to_string(&payload) {
            let _ = nsh_core::storage::Storage::set_item(&key, &json);
        }
    }
    pub(crate) fn snapshot_persisted_emoji_memory(self) -> Option<PersistedEmojiMemory> {
        let uid = self.current_user_id.get_untracked()?;
        if uid.is_nil() {
            return None;
        }
        self.hydrate_emoji_memory_for_user(Some(uid));
        let skin_tone = self.emoji_skin_tone.get_untracked();
        let skin_tone_updated_ms = self.emoji_skin_tone_updated_ms.with(|t| *t);
        let items = self.emoji_memory_records.with(|v| v.clone());
        let dirty = self.emoji_skin_tone_dirty.with(|d| *d);
        if items.is_empty() && skin_tone.is_empty() && !dirty && skin_tone_updated_ms == 0 {
            return None;
        }
        Some(PersistedEmojiMemory {
            v: 1,
            skin_tone,
            skin_tone_updated_ms,
            items,
        })
    }
    // Idempotently merges server/cached `emoji_memory` preferences with local per-user
    // memory (keeping `max(count)` and `max(last_used_ms)` per canonical glyph) and
    // persists the merged result locally. Returns `true` when local history contains
    // items or skin tone not yet present on the remote snapshot (so the caller can
    // backfill `/v1/me/preferences` once).
    pub(crate) fn merge_remote_emoji_memory(self, remote_val: Option<&serde_json::Value>) -> bool {
        let Some(uid) = self.current_user_id.get_untracked().filter(|u| !u.is_nil()) else {
            return false;
        };
        self.hydrate_emoji_memory_for_user(Some(uid));
        let remote = remote_val.and_then(parse_persisted_emoji_memory_value);
        let local_items = self.emoji_memory_records.with(|v| v.clone());
        let local_tone = self.emoji_skin_tone.get_untracked();
        let local_tone_ts = self.emoji_skin_tone_updated_ms.with(|t| *t);
        let skin_dirty = self.emoji_skin_tone_dirty.with(|d| *d);
        let now_ms = Utc::now().timestamp_millis();

        let (merged_items, next_tone, next_tone_ts) = match remote.as_ref() {
            Some(rem) => {
                let merged = merge_emoji_memory_records(&local_items, &rem.items, now_ms);
                // Respect unsynced local changes or strictly newer offline timestamps (including
                // explicit resets to `""`). Otherwise accept the authoritative remote `skin_tone`
                // even when empty (`""` = default yellow) so resets propagate instead of resurrecting.
                let (tone, tone_ts) = if skin_dirty || local_tone_ts > rem.skin_tone_updated_ms {
                    (local_tone.clone(), local_tone_ts)
                } else {
                    (rem.skin_tone.clone(), rem.skin_tone_updated_ms)
                };
                (merged, tone, tone_ts)
            }
            None => (local_items.clone(), local_tone.clone(), local_tone_ts),
        };

        let local_changed = merged_items != local_items
            || next_tone != local_tone
            || next_tone_ts != local_tone_ts;
        if local_changed {
            let ranked = rank_recent_emojis(&merged_items, now_ms);
            self.emoji_memory_records.replace(merged_items.clone());
            self.emoji_skin_tone_updated_ms.replace(next_tone_ts);
            batch(|| {
                self.emoji_skin_tone.set(next_tone.clone());
                self.recent_emojis.set(ranked);
            });
            self.persist_emoji_memory();
        }

        if merged_items.is_empty() && next_tone.is_empty() && next_tone_ts == 0 {
            return false;
        }
        match remote.as_ref() {
            None => true,
            Some(rem) => {
                if next_tone != rem.skin_tone || next_tone_ts > rem.skin_tone_updated_ms {
                    return true;
                }
                merged_items.iter().any(|loc| {
                    rem.items
                        .iter()
                        .find(|r| r.emoji == loc.emoji)
                        .is_none_or(|r| {
                            loc.count > r.count || loc.last_used_ms > r.last_used_ms
                        })
                })
            }
        }
    }
    pub(crate) fn hydrate_emoji_memory_for_user(self, user_id: Option<Uuid>) {
        if let Some(uid) = user_id
            && !uid.is_nil()
            && self.emoji_memory_loaded_user.with(|cur| *cur == Some(uid))
        {
            return;
        }
        let loaded = load_persisted_emoji_memory(user_id);
        let now_ms = Utc::now().timestamp_millis();
        self.emoji_memory_loaded_user
            .replace(user_id.filter(|u| !u.is_nil()));
        if let Some(mem) = loaded {
            let valid_tone =
                oarchat_i18n::emoji_catalog::SKIN_TONES.contains(&mem.skin_tone.as_str());
            let tone = if valid_tone { mem.skin_tone } else { String::new() };
            let ranked = rank_recent_emojis(&mem.items, now_ms);
            self.emoji_memory_records.replace(mem.items);
            self.emoji_skin_tone_updated_ms
                .replace(mem.skin_tone_updated_ms);
            batch(|| {
                self.emoji_skin_tone.set(tone);
                self.recent_emojis.set(ranked);
            });
        }
    }
    pub fn total_unread(self) -> u32 { self.unread_summary_memo.get().total_unread }
    pub fn desktop_badge_count(self) -> u32 { self.unread_summary_memo.get().desktop_badge_count }
    pub fn channel_unread(self) -> u32 { self.unread_summary_memo.get().channel_unread }
    pub fn dm_unread(self) -> u32 { self.unread_summary_memo.get().dm_unread }
    pub fn unread_mentions_count(self) -> u32 { self.unread_summary_memo.get().unread_mentions }
    pub fn unread_threads_count(self) -> u32 { self.unread_summary_memo.get().unread_threads }
    pub fn mobile_messages_unread(self) -> u32 { self.unread_summary_memo.get().mobile_messages_unread }
    // Canonical per-channel actionable badge count matching backend `push.rs::fetch_user_badge_counts`:
    // - `none`/`mute`/`muted`: 0 (suppresses even @mentions)
    // - `mentions` (non-DM): `mention_count` only
    // - default/`all` or DM: `unread_count.max(mention_count)` (includes thread-only @mentions)
    pub(crate) fn actionable_channel_badge_count(
        kind: &str,
        notify_level: &str,
        unread_count: u32,
        mention_count: u32,
    ) -> u32 {
        let is_dm = kind == "dm" || kind == "direct";
        match notify_level {
            "none" | "mute" | "muted" => 0,
            "mentions" if !is_dm => mention_count,
            _ => unread_count.max(mention_count),
        }
    }
    // Returns up to `limit` top actionable unread conversations for desktop tray & Dock menus,
    // prioritized by direct @mentions, then DMs, then most recent activity, matching
    // `desktop_badge_count` and backend push badge rules.
    pub fn desktop_unread_conversations(self, limit: usize) -> Vec<DesktopUnreadConversation> {
        if limit == 0 || self.focus_mode.with(|f| f.active) {
            return Vec::new();
        }
        let mut items: Vec<(bool, bool, i64, u32, DesktopUnreadConversation)> =
            self.channels.with(|chs| {
                chs.iter()
                    .filter_map(|c| {
                        let actionable = Self::actionable_channel_badge_count(
                            c.kind.as_str(),
                            c.notify_level.as_str(),
                            c.unread_count,
                            c.mention_count,
                        );
                        if actionable == 0 {
                            return None;
                        }
                        let is_dm = c.is_direct();
                        let ts = c
                            .last_message_at
                            .map_or(i64::MIN, |dt| dt.timestamp_millis());
                        Some((
                            c.mention_count > 0,
                            is_dm,
                            ts,
                            actionable,
                            DesktopUnreadConversation {
                                channel_id: c.id,
                                name: c.name.clone(),
                                is_dm,
                                is_group_dm: c.is_group_dm,
                                unread_count: actionable,
                                mention_count: c.mention_count,
                            },
                        ))
                    })
                    .collect()
            });
        items.sort_by(|a, b| {
            b.0.cmp(&a.0)
                .then_with(|| b.1.cmp(&a.1))
                .then_with(|| b.2.cmp(&a.2))
                .then_with(|| b.3.cmp(&a.3))
                .then_with(|| a.4.name.cmp(&b.4.name))
        });
        items.into_iter().take(limit).map(|(_, _, _, _, item)| item).collect()
    }
    // Switches directly to `channel_id` on the Home workspace surface (closing Settings & overlays if open).
    pub fn open_conversation_from_desktop_chrome(self, channel_id: Uuid) {
        if self.auth_stage.get_untracked() != AuthStage::Authenticated || channel_id.is_nil() {
            return;
        }
        let exists = self
            .channels
            .with_untracked(|chs| chs.iter().any(|c| c.id == channel_id));
        if !exists {
            return;
        }
        batch(|| {
            if self.overlay.with_untracked(Option::is_some) {
                self.close_overlay();
            }
            if self.command_palette_open.get_untracked() {
                self.close_command_palette();
            }
            if self.settings_open.get_untracked() {
                self.close_settings();
            }
            if self.pad_sidebar_drawer_open.get_untracked() {
                self.close_pad_sidebar_drawer();
            }
            set_defaults!(
                self.workspace_menu_open,
                self.channel_notify_menu_open,
                self.context_menu_message_id,
                self.context_menu_in_thread,
                self.image_context_menu_key,
                self.link_context_menu_key,
                self.hover_menu_open,
                self.reaction_picker_anchor,
            );
            if self.rail_view.get_untracked() != RailView::Home {
                self.rail_view.set(RailView::Home);
            }
            self.mobile_chat_open.set(true);
        });
        self.select_channel(channel_id);
    }
    // Returns `true` in live mode when a channel has messages whose read cursor
    // has neither been confirmed by the server nor is currently covered by an
    // in-flight `PUT /v1/channels/{id}/read`.
    pub(crate) fn channel_read_unconfirmed(self, channel_id: Uuid, last_seq: i64) -> bool {
        if !self.is_live_connected_untracked() || last_seq <= 0 {
            return false;
        }
        self.channel_read_sync.with(|m| {
            m.get(&channel_id)
                .is_some_and(|st| st.confirmed_seq < last_seq && st.inflight_seq < last_seq)
        })
    }
    // Returns `true` when `channel_id` has local unread/mention badges, a local
    // read cursor behind `last_seq`, or an unconfirmed/failed server read cursor
    // that still needs `PUT /v1/channels/{id}/read`.
    pub(crate) fn needs_channel_read_sync(self, channel_id: Uuid) -> bool {
        let ch_state = self.channels.with_untracked(|chs| {
            chs.iter()
                .find(|c| c.id == channel_id)
                .map(|c| (c.unread_count, c.mention_count, c.last_seq, c.last_read_seq))
        });
        let Some((unread, mentions, last_seq, last_read_seq)) = ch_state else {
            return false;
        };
        unread > 0
            || mentions > 0
            || (last_seq > 0
                && (last_read_seq < last_seq || self.channel_read_unconfirmed(channel_id, last_seq)))
    }
    // Returns `true` when thread `root_id` has local unread replies or an
    // unconfirmed/failed thread read PUT that still needs syncing to the server.
    pub(crate) fn needs_thread_read_sync(self, root_id: Uuid) -> bool {
        if self
            .thread_unread_counts
            .with_untracked(|m| m.get(&root_id).copied().unwrap_or(0) > 0)
        {
            return true;
        }
        if !self.is_live_connected_untracked() {
            return false;
        }
        let latest_seq = self
            .threads_meta
            .with_untracked(|m| m.get(&root_id).map(|t| t.last_reply_seq).unwrap_or(0))
            .max(self.messages.with_untracked(|msgs| {
                msgs.iter()
                    .filter(|m| m.id == root_id || m.parent_id == Some(root_id))
                    .map(|m| m.seq)
                    .max()
                    .unwrap_or(0)
            }));
        self.thread_read_sync.with(|m| {
            m.get(&root_id).is_some_and(|st| {
                let target = latest_seq.max(st.failed_seq);
                target > 0 && st.confirmed_seq < target && st.inflight_seq < target
            })
        })
    }
    // Keeps local sidebar snapshot and SQLite/IDB channel cache aligned with a
    // server-confirmed channel read watermark so workspace switches or restarts
    // never flash resurrected unread counts.
    pub(crate) fn clear_channel_threads_read_local(
        self,
        channel_id: Uuid,
        read_seq: i64,
        is_full_read: bool,
    ) {
        if channel_id.is_nil() {
            return;
        }
        let mut candidate_roots: HashSet<Uuid> = self.threads_list.with_untracked(|tl| {
            tl.iter()
                .filter(|m| m.channel_id == channel_id)
                .map(|m| m.id)
                .collect()
        });
        self.messages.with_untracked(|all| {
            for m in all {
                if m.channel_id == channel_id {
                    if let Some(pid) = m.parent_id {
                        candidate_roots.insert(pid);
                    } else {
                        candidate_roots.insert(m.id);
                    }
                }
            }
        });
        self.mentions_list.with_untracked(|ml| {
            for m in ml {
                if m.channel_id == channel_id
                    && let Some(pid) = m.parent_id
                {
                    candidate_roots.insert(pid);
                }
            }
        });
        if candidate_roots.is_empty() {
            return;
        }
        let mut covered_roots: Vec<Uuid> = Vec::new();
        self.thread_unread_counts.with_untracked(|counts| {
            for &rid in &candidate_roots {
                if counts.get(&rid).copied().unwrap_or(0) == 0 {
                    continue;
                }
                let last_reply_seq = self
                    .threads_meta
                    .with_untracked(|meta| meta.get(&rid).map_or(0, |t| t.last_reply_seq))
                    .max(self.messages.with_untracked(|all| {
                        all.iter()
                            .filter(|m| m.parent_id == Some(rid))
                            .map(|m| m.seq)
                            .max()
                            .unwrap_or(0)
                    }));
                if is_full_read || (read_seq > 0 && last_reply_seq > 0 && last_reply_seq <= read_seq) {
                    covered_roots.push(rid);
                }
            }
        });
        if !covered_roots.is_empty() {
            self.thread_unread_counts.update(|counts| {
                for &rid in &covered_roots {
                    counts.remove(&rid);
                }
            });
            if let Some(active_rid) = self.active_thread_root_id.get_untracked()
                && covered_roots.contains(&active_rid)
                && self.thread_unread_below_count.get_untracked() != 0
            {
                self.thread_unread_below_count.set(0);
            }
        }
    }
    pub(crate) fn clear_thread_reply_mentions_up_to_local(
        self,
        root_filter: Option<Uuid>,
        max_seq: Option<i64>,
    ) -> bool {
        let cleared_thread_mentions: Vec<(Uuid, Uuid)> = self.mentions_list.with_untracked(|list| {
            list.iter()
                .filter(|m| {
                    let parent_matches = match root_filter {
                        Some(rid) => m.parent_id == Some(rid),
                        None => m.parent_id.is_some(),
                    };
                    let seq_matches = max_seq.is_none_or(|cap| m.seq <= 0 || m.seq <= cap);
                    parent_matches && seq_matches && self.mention_is_unread(m)
                })
                .map(|m| (m.id, m.channel_id))
                .collect()
        });
        if cleared_thread_mentions.is_empty() {
            return false;
        }
        let mut per_ch: HashMap<Uuid, u32> = HashMap::new();
        self.mentions_meta.update(|meta| {
            for &(mid, cid) in &cleared_thread_mentions {
                *per_ch.entry(cid).or_insert(0) += 1;
                if let Some(entry) = meta.get_mut(&mid) {
                    entry.unread = false;
                } else {
                    let ch_name = self.channels.with_untracked(|chs| {
                        chs.iter()
                            .find(|c| c.id == cid)
                            .map(|c| c.name.clone())
                            .unwrap_or_default()
                    });
                    meta.insert(
                        mid,
                        MentionMeta {
                            channel_name: ch_name,
                            unread: false,
                        },
                    );
                }
            }
        });
        for (cid, dec) in per_ch {
            update_vec_item(self.channels, |c| c.id == cid, |ch| {
                ch.mention_count = ch.mention_count.saturating_sub(dec);
            });
        }
        true
    }
    pub(crate) fn persist_confirmed_channel_read_in_caches(
        self,
        channel_id: Uuid,
        confirmed_read_seq: i64,
    ) {
        if channel_id.is_nil() || confirmed_read_seq <= 0 || self.local_demo_active.get_untracked()
        {
            return;
        }
        let ws_id = self.active_workspace_id.get_untracked();
        if ws_id.is_nil() {
            return;
        }
        update_channel_read_in_sidebar_snapshot(ws_id, channel_id, confirmed_read_seq);
        crate::local_cache::update_cached_channel_read_seq(ws_id, channel_id, confirmed_read_seq);
    }
    // Marks all unread channels, DMs, mentions, and threads as read. Returns `true` if any
    // unread item existed and was cleared.
    pub fn mark_all_conversations_read(self) -> bool {
        if self.auth_stage.get_untracked() != AuthStage::Authenticated {
            return false;
        }
        let unread_cids: Vec<Uuid> = self.channels.with_untracked(|chs| {
            chs.iter()
                .filter(|c| {
                    c.unread_count > 0
                        || c.mention_count > 0
                        || (c.last_seq > 0
                            && (c.last_read_seq < c.last_seq
                                || self.channel_read_unconfirmed(c.id, c.last_seq)))
                })
                .map(|c| c.id)
                .collect()
        });
        let has_unread_threads = self
            .thread_unread_counts
            .with_untracked(|m| m.values().any(|&n| n > 0));
        let has_unread_mentions = self
            .mentions_meta
            .with_untracked(|m| m.values().any(|e| e.unread));
        if unread_cids.is_empty() && !has_unread_threads && !has_unread_mentions {
            return false;
        }
        if has_unread_threads {
            crate::live_api_ext::mark_all_threads_read(self);
        }
        if !unread_cids.is_empty() {
            crate::live_api_ext::mark_channels_read_bulk(self, unread_cids);
        }
        if has_unread_mentions {
            crate::live_api_ext::mark_all_mentions_read(self);
        }
        true
    }
    // Clears unread state for the active channel (and open thread) when the user returns to
    // the focused conversation at the bottom of the stream.
    pub fn mark_active_channel_read_if_visible(self) {
        if self.auth_stage.get_untracked() != AuthStage::Authenticated
            || self.settings_open.get_untracked()
            || !self.desktop_window_focused.get_untracked()
        {
            return;
        }
        let thread_visible = self.right_panel.get_untracked() == RightPanel::Thread
            || self.rail_view.get_untracked() == RailView::Threads;
        if thread_visible
            && !self.thread_show_scroll_to_bottom.get_untracked()
            && let Some(pid) = self.active_thread_root_id.get_untracked()
            && self.needs_thread_read_sync(pid)
        {
            crate::live_api_ext::mark_thread_read(self, pid);
        }
        let is_compact = self.viewport_flags_memo.get_untracked().is_compact_shell;
        if self.rail_view.get_untracked() == RailView::Home
            && (!is_compact || self.mobile_chat_open.get_untracked())
            && !self.show_scroll_to_bottom.get_untracked()
        {
            let active_id = self.active_channel_id.get_untracked();
            if !active_id.is_nil()
                && self.channel_has_newer_gap.get_untracked() != Some(active_id)
                && self.needs_channel_read_sync(active_id)
            {
                crate::live_api_ext::mark_channel_read_live(self, active_id);
            }
        }
    }
    pub fn active_channel(self) -> Option<ChannelItem> { let id = self.active_channel_id.get(); self.channels.with(|chs| chs.iter().find(|c| c.id == id).cloned()) }
    pub fn active_workspace(self) -> Option<WorkspaceItem> { let id = self.active_workspace_id.get(); self.workspaces.with(|ws| ws.iter().find(|w| w.id == id).cloned()) }
    pub(crate) fn register_upload_cancel_flag(
        self,
        upload_id: Uuid,
    ) -> std::sync::Arc<std::sync::atomic::AtomicBool> {
        let flag = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        self.active_upload_cancels.with(|m| {
            m.insert(upload_id, std::sync::Arc::clone(&flag));
        });
        flag
    }
    pub(crate) fn trigger_upload_cancel(self, upload_id: Uuid) {
        if let Some(flag) = self.active_upload_cancels.with(|m| m.remove(&upload_id)) {
            flag.store(true, std::sync::atomic::Ordering::Relaxed);
        }
        crate::live_api_ext::abort_web_upload_if_active(upload_id);
    }
    pub(crate) fn clear_upload_cancel_flag(self, upload_id: Uuid) {
        self.active_upload_cancels.with(|m| {
            m.remove(&upload_id);
        });
        crate::live_api_ext::clear_web_upload_handle(upload_id);
    }
    fn release_upload_item_previews(self, scope: ComposerScope, cancel_remote_orphans: bool) {
        let items = self.upload_items_signal(scope).get_untracked();
        for item in items {
            self.trigger_upload_cancel(item.id);
            if let Some(ref uri) = item.preview_uri {
                revoke_blob_url_if_needed(uri.as_str());
            }
            if cancel_remote_orphans
                && let Some((fid, sgen)) = self.active_upload_remote_files.with(|m| m.remove(&item.id))
            {
                crate::live_api_ext::schedule_orphan_file_delete(self, fid, sgen);
            }
        }
        if scope == ComposerScope::Main {
            let legacy_ids: Vec<Uuid> = self.uploading_files.with_untracked(|u| u.iter().map(|(id, _)| *id).collect());
            for id in legacy_ids {
                self.trigger_upload_cancel(id);
            }
        }
    }
    fn release_draft_previews_and_orphans(self, draft: ChannelAttachmentDraft, cancel_remote_orphans: bool) {
        if cancel_remote_orphans && self.is_live_connected_untracked() && !draft.pending_attachments.is_empty() {
            let sgen = crate::local_cache::current_session_generation();
            for att in draft.pending_attachments {
                crate::live_api_ext::schedule_orphan_file_delete(self, att.id, sgen);
            }
        }
        for item in draft.upload_items {
            self.trigger_upload_cancel(item.id);
            if let Some(ref uri) = item.preview_uri {
                revoke_blob_url_if_needed(uri.as_str());
            }
            if cancel_remote_orphans
                && let Some((fid, sgen)) = self.active_upload_remote_files.with(|m| m.remove(&item.id))
            {
                crate::live_api_ext::schedule_orphan_file_delete(self, fid, sgen);
            }
        }
        for (id, _) in draft.uploading_files {
            self.trigger_upload_cancel(id);
            if cancel_remote_orphans
                && let Some((fid, sgen)) = self.active_upload_remote_files.with(|m| m.remove(&id))
            {
                crate::live_api_ext::schedule_orphan_file_delete(self, fid, sgen);
            }
        }
    }
    pub(crate) fn stash_active_channel_attachments(self, channel_id: Uuid) {
        let pending = self.pending_attachments.get_untracked();
        let uploads = self.upload_items.get_untracked();
        let legacy = self.uploading_files.get_untracked();
        let draft = ChannelAttachmentDraft {
            channel_id,
            pending_attachments: pending,
            upload_items: uploads,
            uploading_files: legacy,
        };
        batch(|| {
            if !self.pending_attachments.with_untracked(Vec::is_empty) {
                self.pending_attachments.set(Vec::new());
            }
            if !self.upload_items.with_untracked(Vec::is_empty) {
                self.upload_items.set(Vec::new());
            }
            if !self.uploading_files.with_untracked(Vec::is_empty) {
                self.uploading_files.set(Vec::new());
            }
            if !channel_id.is_nil() {
                if draft.is_empty() {
                    if self.channel_attachment_drafts.with_untracked(|m| m.contains_key(&channel_id)) {
                        self.channel_attachment_drafts.update(|m| { m.remove(&channel_id); });
                    }
                } else {
                    self.channel_attachment_drafts.update(|m| { m.insert(channel_id, draft); });
                }
            } else if !draft.is_empty() {
                self.release_draft_previews_and_orphans(draft, true);
            }
        });
    }
    pub(crate) fn restore_channel_attachments(self, channel_id: Uuid) {
        let mut restored = None;
        if !channel_id.is_nil()
            && self.channel_attachment_drafts.with_untracked(|m| m.contains_key(&channel_id))
        {
            self.channel_attachment_drafts.update(|m| {
                restored = m.remove(&channel_id);
            });
        }
        let draft = restored.unwrap_or_default();
        batch(|| {
            self.pending_attachments.set(draft.pending_attachments);
            self.upload_items.set(draft.upload_items);
            self.uploading_files.set(draft.uploading_files);
        });
    }
    pub(crate) fn stash_active_thread_attachments(self, root_id: Option<Uuid>) {
        let pending = self.thread_pending_attachments.get_untracked();
        let uploads = self.thread_upload_items.get_untracked();
        let ch_id = root_id
            .and_then(|rid| {
                self.messages
                    .with_untracked(|all| all.iter().find(|m| m.id == rid).map(|m| m.channel_id))
                    .or_else(|| {
                        self.threads_list
                            .with_untracked(|tl| tl.iter().find(|m| m.id == rid).map(|m| m.channel_id))
                    })
            })
            .unwrap_or_else(|| self.active_channel_id.get_untracked());
        let draft = ChannelAttachmentDraft {
            channel_id: ch_id,
            pending_attachments: pending,
            upload_items: uploads,
            uploading_files: Vec::new(),
        };
        batch(|| {
            if !self.thread_pending_attachments.with_untracked(Vec::is_empty) {
                self.thread_pending_attachments.set(Vec::new());
            }
            if !self.thread_upload_items.with_untracked(Vec::is_empty) {
                self.thread_upload_items.set(Vec::new());
            }
            if let Some(rid) = root_id.filter(|id| !id.is_nil()) {
                if draft.is_empty() {
                    if self.thread_attachment_drafts.with_untracked(|m| m.contains_key(&rid)) {
                        self.thread_attachment_drafts.update(|m| { m.remove(&rid); });
                    }
                } else {
                    self.thread_attachment_drafts.update(|m| { m.insert(rid, draft); });
                }
            } else if !draft.is_empty() {
                self.release_draft_previews_and_orphans(draft, true);
            }
        });
    }
    pub(crate) fn restore_thread_attachments(self, root_id: Uuid) {
        let mut restored = None;
        if !root_id.is_nil()
            && self.thread_attachment_drafts.with_untracked(|m| m.contains_key(&root_id))
        {
            self.thread_attachment_drafts.update(|m| {
                restored = m.remove(&root_id);
            });
        }
        let draft = restored.unwrap_or_default();
        batch(|| {
            self.thread_pending_attachments.set(draft.pending_attachments);
            self.thread_upload_items.set(draft.upload_items);
        });
    }
    pub(crate) fn discard_stashed_channel_attachments(self, channel_id: Uuid) {
        let mut removed = Vec::new();
        if self.channel_attachment_drafts.with_untracked(|m| m.contains_key(&channel_id)) {
            self.channel_attachment_drafts.update(|m| {
                if let Some(d) = m.remove(&channel_id) {
                    removed.push(d);
                }
            });
        }
        if self
            .thread_attachment_drafts
            .with_untracked(|m| m.values().any(|d| d.channel_id == channel_id))
        {
            self.thread_attachment_drafts.update(|m| {
                let stale_roots: Vec<Uuid> = m
                    .iter()
                    .filter(|(_, d)| d.channel_id == channel_id)
                    .map(|(rid, _)| *rid)
                    .collect();
                for rid in stale_roots {
                    if let Some(d) = m.remove(&rid) {
                        removed.push(d);
                    }
                }
            });
        }
        for draft in removed {
            self.release_draft_previews_and_orphans(draft, true);
        }
        crate::media_staging::discard_stashed_media_staging_for_channel(self, channel_id);
    }
    pub(crate) fn discard_stashed_thread_attachments_for_channel_or_roots(
        self,
        channel_id: Option<Uuid>,
        root_ids: &HashSet<Uuid>,
    ) {
        if channel_id.is_none() && root_ids.is_empty() {
            return;
        }
        let mut removed = Vec::new();
        let has_match = self.thread_attachment_drafts.with_untracked(|m| {
            m.iter().any(|(rid, d)| {
                root_ids.contains(rid) || channel_id.is_some_and(|cid| d.channel_id == cid)
            })
        });
        if has_match {
            self.thread_attachment_drafts.update(|m| {
                let keys: Vec<Uuid> = m
                    .iter()
                    .filter(|(rid, d)| {
                        root_ids.contains(rid)
                            || channel_id.is_some_and(|cid| d.channel_id == cid)
                    })
                    .map(|(rid, _)| *rid)
                    .collect();
                for id in keys {
                    if let Some(d) = m.remove(&id) {
                        removed.push(d);
                    }
                }
            });
        }
        for draft in removed {
            self.release_draft_previews_and_orphans(draft, true);
        }
        crate::media_staging::discard_stashed_media_staging_for_channel_or_roots(
            self,
            channel_id,
            root_ids,
        );
    }
    pub(crate) fn discard_stashed_thread_attachments_for_roots(self, root_ids: &HashSet<Uuid>) {
        self.discard_stashed_thread_attachments_for_channel_or_roots(None, root_ids);
    }
    pub(crate) fn discard_all_stashed_attachment_drafts(self, cancel_remote_orphans: bool) {
        let mut drafts = Vec::new();
        if !self.channel_attachment_drafts.with_untracked(HashMap::is_empty) {
            self.channel_attachment_drafts.update(|m| {
                drafts.extend(m.drain().map(|(_, d)| d));
            });
        }
        if !self.thread_attachment_drafts.with_untracked(HashMap::is_empty) {
            self.thread_attachment_drafts.update(|m| {
                drafts.extend(m.drain().map(|(_, d)| d));
            });
        }
        for draft in drafts {
            self.release_draft_previews_and_orphans(draft, cancel_remote_orphans);
        }
        crate::media_staging::discard_all_stashed_media_staging(self);
        self.pending_media_auto_send.set(None);
        let remaining_flags: Vec<_> = self.active_upload_cancels.with(|m| m.drain().map(|(_, f)| f).collect());
        for flag in remaining_flags {
            flag.store(true, std::sync::atomic::Ordering::Relaxed);
        }
        crate::live_api_ext::abort_all_web_uploads();
    }
    pub(crate) fn is_upload_target_displayed_untracked(
        self,
        scope: ComposerScope,
        channel_id: Uuid,
        thread_root_id: Option<Uuid>,
    ) -> bool {
        match scope {
            ComposerScope::Main => self.active_channel_id.get_untracked() == channel_id,
            ComposerScope::Thread => self.active_thread_root_id.get_untracked() == thread_root_id,
        }
    }
    pub(crate) fn has_active_upload_for_target(
        self,
        scope: ComposerScope,
        channel_id: Uuid,
        thread_root_id: Option<Uuid>,
        upload_id: Uuid,
    ) -> bool {
        if self.is_upload_target_displayed_untracked(scope, channel_id, thread_root_id) {
            return self
                .upload_items_signal(scope)
                .with_untracked(|list| list.iter().any(|u| u.id == upload_id && u.is_active()));
        }
        match scope {
            ComposerScope::Main => self.channel_attachment_drafts.with_untracked(|m| {
                m.get(&channel_id)
                    .is_some_and(|d| d.upload_items.iter().any(|u| u.id == upload_id && u.is_active()))
            }),
            ComposerScope::Thread => thread_root_id.is_some_and(|rid| {
                self.thread_attachment_drafts.with_untracked(|m| {
                    m.get(&rid)
                        .is_some_and(|d| d.upload_items.iter().any(|u| u.id == upload_id && u.is_active()))
                })
            }),
        }
    }
    pub(crate) fn update_upload_item_for_target(
        self,
        scope: ComposerScope,
        channel_id: Uuid,
        thread_root_id: Option<Uuid>,
        upload_id: Uuid,
        f: impl FnOnce(&mut ComposerUploadItem),
    ) -> bool {
        if self.is_upload_target_displayed_untracked(scope, channel_id, thread_root_id) {
            let sig = self.upload_items_signal(scope);
            let mut updated = false;
            if sig.with_untracked(|list| list.iter().any(|u| u.id == upload_id)) {
                sig.update(|list| {
                    if let Some(item) = list.iter_mut().find(|u| u.id == upload_id) {
                        f(item);
                        updated = true;
                    }
                });
            }
            return updated;
        }
        match scope {
            ComposerScope::Main => {
                let mut updated = false;
                if self.channel_attachment_drafts.with_untracked(|m| {
                    m.get(&channel_id)
                        .is_some_and(|d| d.upload_items.iter().any(|u| u.id == upload_id))
                }) {
                    self.channel_attachment_drafts.update(|m| {
                        if let Some(draft) = m.get_mut(&channel_id)
                            && let Some(item) = draft.upload_items.iter_mut().find(|u| u.id == upload_id)
                        {
                            f(item);
                            updated = true;
                        }
                    });
                }
                updated
            }
            ComposerScope::Thread => {
                let Some(rid) = thread_root_id else { return false };
                let mut updated = false;
                if self.thread_attachment_drafts.with_untracked(|m| {
                    m.get(&rid)
                        .is_some_and(|d| d.upload_items.iter().any(|u| u.id == upload_id))
                }) {
                    self.thread_attachment_drafts.update(|m| {
                        if let Some(draft) = m.get_mut(&rid)
                            && let Some(item) = draft.upload_items.iter_mut().find(|u| u.id == upload_id)
                        {
                            f(item);
                            updated = true;
                        }
                    });
                }
                updated
            }
        }
    }
    pub(crate) fn complete_upload_for_target(
        self,
        scope: ComposerScope,
        channel_id: Uuid,
        thread_root_id: Option<Uuid>,
        upload_id: Uuid,
        att: AttachmentItem,
    ) -> bool {
        if !self.has_active_upload_for_target(scope, channel_id, thread_root_id, upload_id) {
            return false;
        }
        if self.is_upload_target_displayed_untracked(scope, channel_id, thread_root_id) {
            let items_sig = self.upload_items_signal(scope);
            let pending_sig = self.pending_attachments_signal(scope);
            batch(|| {
                retain_vec_if(items_sig, |u| u.id != upload_id);
                if scope == ComposerScope::Main {
                    retain_vec_if(self.uploading_files, |(id, _)| *id != upload_id);
                }
                pending_sig.update(|l| l.push(att));
            });
            return true;
        }
        match scope {
            ComposerScope::Main => {
                let mut completed = false;
                self.channel_attachment_drafts.update(|m| {
                    if let Some(draft) = m.get_mut(&channel_id)
                        && draft.upload_items.iter().any(|u| u.id == upload_id && u.is_active())
                    {
                        draft.upload_items.retain(|u| u.id != upload_id);
                        draft.uploading_files.retain(|(id, _)| *id != upload_id);
                        draft.pending_attachments.push(att);
                        completed = true;
                    }
                });
                completed
            }
            ComposerScope::Thread => {
                let Some(rid) = thread_root_id else { return false };
                let mut completed = false;
                self.thread_attachment_drafts.update(|m| {
                    if let Some(draft) = m.get_mut(&rid)
                        && draft.upload_items.iter().any(|u| u.id == upload_id && u.is_active())
                    {
                        draft.upload_items.retain(|u| u.id != upload_id);
                        draft.pending_attachments.push(att);
                        completed = true;
                    }
                });
                completed
            }
        }
    }
    pub(crate) fn fail_upload_for_target(
        self,
        scope: ComposerScope,
        channel_id: Uuid,
        thread_root_id: Option<Uuid>,
        upload_id: Uuid,
        err_msg: String,
        retry_buf: Option<std::sync::Arc<Vec<u8>>>,
    ) -> bool {
        if self.is_upload_target_displayed_untracked(scope, channel_id, thread_root_id) {
            let items_sig = self.upload_items_signal(scope);
            let mut failed = false;
            batch(|| {
                if scope == ComposerScope::Main {
                    retain_vec_if(self.uploading_files, |(id, _)| *id != upload_id);
                }
                if items_sig.with_untracked(|list| list.iter().any(|u| u.id == upload_id)) {
                    items_sig.update(|list| {
                        if let Some(item) = list.iter_mut().find(|u| u.id == upload_id) {
                            item.phase = ComposerUploadPhase::Failed;
                            item.progress_pct = None;
                            item.uploaded_bytes = 0;
                            item.error_text = Some(err_msg);
                            item.retry_bytes = retry_buf;
                            failed = true;
                        }
                    });
                }
            });
            return failed;
        }
        match scope {
            ComposerScope::Main => {
                let mut failed = false;
                self.channel_attachment_drafts.update(|m| {
                    if let Some(draft) = m.get_mut(&channel_id) {
                        draft.uploading_files.retain(|(id, _)| *id != upload_id);
                        if let Some(item) = draft.upload_items.iter_mut().find(|u| u.id == upload_id) {
                            item.phase = ComposerUploadPhase::Failed;
                            item.progress_pct = None;
                            item.uploaded_bytes = 0;
                            item.error_text = Some(err_msg);
                            item.retry_bytes = retry_buf;
                            failed = true;
                        }
                    }
                });
                failed
            }
            ComposerScope::Thread => {
                let Some(rid) = thread_root_id else { return false };
                let mut failed = false;
                self.thread_attachment_drafts.update(|m| {
                    if let Some(draft) = m.get_mut(&rid)
                        && let Some(item) = draft.upload_items.iter_mut().find(|u| u.id == upload_id)
                    {
                        item.phase = ComposerUploadPhase::Failed;
                        item.progress_pct = None;
                        item.uploaded_bytes = 0;
                        item.error_text = Some(err_msg);
                        item.retry_bytes = retry_buf;
                        failed = true;
                    }
                });
                failed
            }
        }
    }
    pub(crate) fn remove_upload_item_for_target(
        self,
        scope: ComposerScope,
        channel_id: Uuid,
        thread_root_id: Option<Uuid>,
        upload_id: Uuid,
    ) {
        let mut release_preview: Option<SharedString> = None;
        if self.is_upload_target_displayed_untracked(scope, channel_id, thread_root_id) {
            if scope == ComposerScope::Main {
                retain_vec_if(self.uploading_files, |(id, _)| *id != upload_id);
            }
            self.upload_items_signal(scope).update(|items| {
                if let Some(pos) = items.iter().position(|u| u.id == upload_id) {
                    release_preview = items.remove(pos).preview_uri;
                }
            });
        } else {
            match scope {
                ComposerScope::Main => {
                    self.channel_attachment_drafts.update(|m| {
                        if let Some(draft) = m.get_mut(&channel_id) {
                            draft.uploading_files.retain(|(id, _)| *id != upload_id);
                            if let Some(pos) =
                                draft.upload_items.iter().position(|u| u.id == upload_id)
                            {
                                release_preview = draft.upload_items.remove(pos).preview_uri;
                            }
                        }
                    });
                }
                ComposerScope::Thread => {
                    if let Some(rid) = thread_root_id {
                        self.thread_attachment_drafts.update(|m| {
                            if let Some(draft) = m.get_mut(&rid)
                                && let Some(pos) =
                                    draft.upload_items.iter().position(|u| u.id == upload_id)
                            {
                                release_preview = draft.upload_items.remove(pos).preview_uri;
                            }
                        });
                    }
                }
            }
        }
        if let Some(uri) = release_preview {
            revoke_blob_url_if_needed(&uri);
        }
    }
    pub(crate) fn remove_legacy_uploading_file_for_target(self, channel_id: Uuid, upload_id: Uuid) {
        if self.active_channel_id.get_untracked() == channel_id {
            retain_vec_if(self.uploading_files, |(id, _)| *id != upload_id);
        } else if self.channel_attachment_drafts.with_untracked(|m| {
            m.get(&channel_id)
                .is_some_and(|d| d.uploading_files.iter().any(|(id, _)| *id == upload_id))
        }) {
            self.channel_attachment_drafts.update(|m| {
                if let Some(draft) = m.get_mut(&channel_id) {
                    draft.uploading_files.retain(|(id, _)| *id != upload_id);
                }
            });
        }
    }
    pub fn channel_attachment_badge_summary(self, channel_id: Uuid) -> ChannelAttachmentBadgeSummary {
        let summarize = |pending: &[AttachmentItem], uploads: &[ComposerUploadItem], legacy: &[(Uuid, String)]| {
            let mut active_uploads = 0usize;
            let mut weighted_num: u128 = 0;
            let mut weighted_den: u128 = 0;
            let mut plain_sum = 0u64;
            let mut legacy_extra = 0usize;
            let mut failed_count = 0usize;
            for u in uploads {
                if u.is_active() {
                    active_uploads += 1;
                    let p = u.progress_pct.unwrap_or(match u.phase {
                        ComposerUploadPhase::Queued => 0,
                        ComposerUploadPhase::Preparing => 4,
                        ComposerUploadPhase::Uploading => 5,
                        ComposerUploadPhase::Finalizing => 96,
                        ComposerUploadPhase::Failed => 0,
                    });
                    plain_sum += u64::from(p);
                    if u.size_bytes > 0 {
                        weighted_num += u128::from(u.size_bytes) * u128::from(p);
                        weighted_den += u128::from(u.size_bytes);
                    }
                } else {
                    failed_count += 1;
                }
            }
            for (lid, _) in legacy {
                if !uploads.iter().any(|u| u.id == *lid) {
                    active_uploads += 1;
                    legacy_extra += 1;
                    plain_sum += 5;
                }
            }
            let avg_progress_pct = if active_uploads == 0 {
                0
            } else if weighted_den > 0 && legacy_extra == 0 {
                ((weighted_num / weighted_den) as u8).min(99)
            } else {
                (plain_sum / active_uploads as u64).min(99) as u8
            };
            ChannelAttachmentBadgeSummary {
                active_uploads,
                avg_progress_pct,
                ready_count: pending.len(),
                failed_count,
            }
        };
        if self.active_channel_id.get() == channel_id {
            self.pending_attachments.with(|p| {
                self.upload_items.with(|u| {
                    self.uploading_files.with(|l| summarize(p, u, l))
                })
            })
        } else {
            self.channel_attachment_drafts.with(|m| {
                m.get(&channel_id)
                    .map(|d| summarize(&d.pending_attachments, &d.upload_items, &d.uploading_files))
                    .unwrap_or_default()
            })
        }
    }
    pub(crate) fn discard_composer_attachments_and_uploads(self, scope: ComposerScope) {
        let staged = self.pending_attachments_signal(scope).get_untracked();
        if self.is_live_connected_untracked() && !staged.is_empty() {
            let sgen = crate::local_cache::current_session_generation();
            for att in staged {
                crate::live_api_ext::schedule_orphan_file_delete(self, att.id, sgen);
            }
        }
        self.release_upload_item_previews(scope, true);
        crate::media_staging::discard_stashed_media_staging_for_scope(self, scope);
        batch(|| {
            self.pending_attachments_signal(scope).set(Vec::new());
            self.upload_items_signal(scope).set(Vec::new());
            if scope == ComposerScope::Main {
                self.uploading_files.set(Vec::new());
            }
        });
    }
    pub fn open_thread(self, root_id: Uuid) {
        let ch_id = self.messages.with_untracked(|all| all.iter().find(|m| m.id == root_id).map(|m| m.channel_id))
            .or_else(|| self.threads_list.with_untracked(|tl| tl.iter().find(|m| m.id == root_id).map(|m| m.channel_id)))
            .unwrap_or_else(|| self.active_channel_id.get_untracked());
        let was_open_in_drawer = self.right_panel.get_untracked() == RightPanel::Thread;
        let prev_root = self.active_thread_root_id.get_untracked();
        let switched_root = prev_root != Some(root_id);
        batch(|| {
            if switched_root {
                self.stash_active_thread_attachments(prev_root);
                self.restore_thread_attachments(root_id);
                set_defaults!(
                    self.thread_reply_draft, self.thread_emoji_open, self.emoji_picker_for_thread,
                    self.thread_mention_manual_open,
                    self.thread_editing_message_id, self.thread_editing_original_body, self.stashed_thread_pre_edit_draft,
                );
            }
            if switched_root || !was_open_in_drawer {
                set_defaults!(
                    self.thread_show_scroll_to_bottom,
                    self.thread_unread_below_count,
                    self.thread_scroll_to_message_request,
                    self.thread_scroll_to_bottom_animate,
                );
                self.thread_open_seq
                    .set(self.thread_open_seq.get_untracked().wrapping_add(1));
            }
            self.active_thread_root_id.set(Some(root_id));
            self.thread_following.set(self.is_thread_followed_untracked(root_id));
            self.set_right_panel_adaptive(RightPanel::Thread);
            set_defaults!(self.context_menu_message_id, self.image_context_menu_key, self.link_context_menu_key, self.hover_menu_open);
        });
        crate::local_cache::hydrate_cached_thread_replies(self, root_id, ch_id);
        crate::live_api_ext::mark_thread_read(self, root_id);
        if self.is_live_connected_untracked() {
            live_api::fetch_thread_replies(self, root_id, ch_id);
        }
    }
    pub fn open_thread_in_threads_pane(self, root_id: Uuid) {
        let ch_id = self.messages.with_untracked(|all| all.iter().find(|m| m.id == root_id).map(|m| m.channel_id))
            .or_else(|| self.threads_list.with_untracked(|tl| tl.iter().find(|m| m.id == root_id).map(|m| m.channel_id)))
            .unwrap_or_else(|| self.active_channel_id.get_untracked());
        let prev_root = self.active_thread_root_id.get_untracked();
        let switched_root = prev_root != Some(root_id);
        batch(|| {
            if switched_root {
                self.stash_active_thread_attachments(prev_root);
                self.restore_thread_attachments(root_id);
                set_defaults!(
                    self.thread_reply_draft, self.thread_emoji_open, self.emoji_picker_for_thread,
                    self.thread_mention_manual_open,
                    self.thread_editing_message_id, self.thread_editing_original_body, self.stashed_thread_pre_edit_draft,
                    self.thread_show_scroll_to_bottom, self.thread_unread_below_count,
                    self.thread_scroll_to_message_request, self.thread_scroll_to_bottom_animate,
                );
                self.thread_open_seq
                    .set(self.thread_open_seq.get_untracked().wrapping_add(1));
            }
            self.active_thread_root_id.set(Some(root_id));
            self.thread_following.set(self.is_thread_followed_untracked(root_id));
            if self.right_panel.get_untracked() == RightPanel::Thread {
                self.right_panel.set(RightPanel::None);
                self.pad_sidebar_drawer_open.set(false);
            }
            set_defaults!(self.context_menu_message_id, self.image_context_menu_key, self.link_context_menu_key, self.hover_menu_open);
        });
        crate::local_cache::hydrate_cached_thread_replies(self, root_id, ch_id);
        crate::live_api_ext::mark_thread_read(self, root_id);
        if self.is_live_connected_untracked() {
            live_api::fetch_thread_replies(self, root_id, ch_id);
        }
    }
    pub fn pending_attachments_signal(self, scope: ComposerScope) -> Signal<Vec<AttachmentItem>> {
        match scope {
            ComposerScope::Main => self.pending_attachments,
            ComposerScope::Thread => self.thread_pending_attachments,
        }
    }
    pub fn upload_items_signal(self, scope: ComposerScope) -> Signal<Vec<ComposerUploadItem>> {
        match scope {
            ComposerScope::Main => self.upload_items,
            ComposerScope::Thread => self.thread_upload_items,
        }
    }
    pub fn has_active_uploads(self, scope: ComposerScope) -> bool {
        let rich = self.upload_items_signal(scope).with(|list| list.iter().any(ComposerUploadItem::is_active));
        rich || (scope == ComposerScope::Main && self.uploading_files.with(|u| !u.is_empty()))
            || crate::media_staging::is_stashed_media_sending_for_scope(self, scope)
    }
    pub fn has_active_uploads_untracked(self, scope: ComposerScope) -> bool {
        let rich = self.upload_items_signal(scope).with_untracked(|list| list.iter().any(ComposerUploadItem::is_active));
        rich || (scope == ComposerScope::Main && self.uploading_files.with_untracked(|u| !u.is_empty()))
            || crate::media_staging::is_stashed_media_sending_for_scope_untracked(self, scope)
    }
    pub fn remaining_attachment_slots_untracked(self, scope: ComposerScope) -> usize {
        let staged = self.pending_attachments_signal(scope).with_untracked(Vec::len);
        let active_rich = self.upload_items_signal(scope).with_untracked(|list| {
            list.iter().filter(|u| u.is_active()).count()
        });
        let legacy = if scope == ComposerScope::Main {
            self.uploading_files.with_untracked(|u| {
                u.iter().filter(|(id, _)| {
                    self.upload_items.with_untracked(|items| !items.iter().any(|x| x.id == *id))
                }).count()
            })
        } else {
            0
        };
        let stashed = crate::media_staging::stashed_media_count_untracked(self, scope);
        MAX_ATTACHMENTS_PER_MSG.saturating_sub(staged + active_rich + legacy + stashed)
    }
    pub fn show_uploading_wait_toast(self) {
        self.toast_info("composerSendWaitingUploadToast");
    }
    pub fn is_thread_followed(self, root_id: Uuid) -> bool {
        self.followed_thread_ids.with(|s| s.contains(&root_id))
            || self.threads_meta.with(|m| m.get(&root_id).is_some_and(|t| t.following))
    }
    pub fn is_thread_followed_untracked(self, root_id: Uuid) -> bool {
        self.followed_thread_ids.with_untracked(|s| s.contains(&root_id))
            || self.threads_meta.with_untracked(|m| m.get(&root_id).is_some_and(|t| t.following))
    }
    pub fn thread_summary_meta_for(self, root_id: Uuid) -> Option<ThreadSummaryMeta> {
        self.threads_meta.with(|m| m.get(&root_id).cloned())
    }
    pub fn dispatch_composer_editor_action(self, action: ComposerEditorAction) -> bool { if !self.composer_editor_mounted.get_untracked() { return false; } let n = self.composer_editor_action_seq.get_untracked().wrapping_add(1); self.composer_editor_action_seq.set(n); self.composer_editor_action.set(Some((n, action))); true }
    pub fn toggle_saved(self, msg_id: Uuid) {
        let prev_item = self.saved_items.with_untracked(|items| items.iter().find(|m| m.id == msg_id).cloned());
        let prev_meta = self.saved_meta.with_untracked(|m| m.get(&msg_id).cloned());
        let added = self.toggle_bookmark_list(msg_id, self.saved_ids, self.saved_items, true, "toastMessageSaved", "toastMessageUnsaved");
        if self.is_live_connected_untracked() {
            live_api::toggle_live_saved(self, msg_id, added, prev_item, prev_meta);
        }
    }
    pub fn remove_saved(self, msg_id: Uuid) {
        let existed = self.saved_ids.with_untracked(|ids| ids.contains(&msg_id))
            || self.saved_items.with_untracked(|items| items.iter().any(|m| m.id == msg_id));
        if !existed {
            return;
        }
        let prev_item = self.saved_items.with_untracked(|items| items.iter().find(|m| m.id == msg_id).cloned());
        let prev_meta = self.saved_meta.with_untracked(|m| m.get(&msg_id).cloned());
        batch(|| {
            self.saved_ids.update(|ids| { ids.remove(&msg_id); });
            self.saved_items.update(|items| items.retain(|m| m.id != msg_id));
            self.saved_meta.update(|meta| { meta.remove(&msg_id); });
            update_vec_item(self.messages, |m| m.id == msg_id, |m| { m.saved = false; });
            if matches!(self.overlay.get_untracked(), Some(ActiveOverlay::SavedActionSheet(id)) if id == msg_id) {
                self.overlay.set(None);
            }
        });
        self.toast_info("toastMessageUnsaved");
        if self.is_live_connected_untracked() {
            live_api::toggle_live_saved(self, msg_id, false, prev_item, prev_meta);
        }
    }
    pub fn saved_meta_for(self, msg_id: Uuid) -> Option<SavedMeta> {
        self.saved_meta.with(|m| m.get(&msg_id).cloned())
    }
    pub fn pinned_meta_for(self, msg_id: Uuid) -> Option<PinnedMeta> {
        self.pinned_meta.with(|m| m.get(&msg_id).cloned())
    }
    pub fn close_pad_sidebar_drawer(self) {
        if self.pad_sidebar_drawer_open.get_untracked() {
            self.pad_sidebar_drawer_open.set(false);
        }
    }
    pub fn toggle_channel_sidebar(self) {
        let vf = self.viewport_flags_memo.get_untracked();
        if vf.is_compact_shell {
            return;
        }
        batch(|| {
            self.workspace_menu_open.set(false);
            self.channel_notify_menu_open.set(false);
            if vf.sidebar_as_drawer {
                let next = !self.pad_sidebar_drawer_open.get_untracked();
                if next {
                    self.notebook.panel_editing.set(false);
                    self.right_panel.set(RightPanel::None);
                }
                self.pad_sidebar_drawer_open.set(next);
            } else {
                let next_collapsed = !self.sidebar_collapsed_desktop.get_untracked();
                self.sidebar_auto_tucked.set(false);
                if !next_collapsed
                    && vf.tuck_sidebar_for_right
                    && self.right_panel.get_untracked() != RightPanel::None
                {
                    self.notebook.panel_editing.set(false);
                    self.right_panel.set(RightPanel::None);
                }
                self.sidebar_collapsed_desktop.set(next_collapsed);
            }
        });
    }
    pub fn set_right_panel_adaptive(self, panel: RightPanel) {
        let vf = self.viewport_flags_memo.get_untracked();
        if panel != RightPanel::None && vf.is_touch_or_compact {
            dismiss_keyboard();
        }
        batch(|| {
            if panel != RightPanel::ChannelNotebook {
                self.notebook.panel_editing.set(false);
            }
            if panel != RightPanel::None {
                self.pad_sidebar_drawer_open.set(false);
                if vf.tuck_sidebar_for_right && !self.sidebar_collapsed_desktop.get_untracked() {
                    self.sidebar_collapsed_desktop.set(true);
                    self.sidebar_auto_tucked.set(true);
                }
            } else if self.sidebar_auto_tucked.get_untracked() {
                self.sidebar_auto_tucked.set(false);
                self.sidebar_collapsed_desktop.set(false);
            }
            self.right_panel.set(panel);
        });
    }
    pub fn open_pinned_panel(self) {
        let cid = self.active_channel_id.get_untracked();
        self.set_right_panel_adaptive(RightPanel::Pinned);
        if !cid.is_nil() && self.is_live_connected_untracked() {
            crate::live_api_ext::fetch_channel_pinned(self, cid);
        }
    }
    // Opens Settings at the index level on mobile (and current section on desktop).
    pub fn open_settings_index(self) {
        dismiss_keyboard();
        batch(|| {
            self.support.rotate_hmac_confirm_open.set(false);
            self.developer_docs_open.set(false);
            self.dismiss_workspace_app_transient_overlays(false);
            self.pad_sidebar_drawer_open.set(false);
            self.mobile_settings_direct_detail.set(false);
            self.mobile_settings_detail_open.set(false);
            self.workspace_subview.set(None);
            self.clear_workspace_subview_ephemeral();
            self.settings_open.set(true);
        });
    }
    // Whether the current build/test run is subject to iOS App Store (3.1.3(c)/(f)) /
    // Google Play zero-commission isolation, which completely hides all Billing UI,
    // pricing, upgrade buttons, and external checkout/portal links.
    pub fn is_mobile_store_billing_hidden(self) -> bool {
        self.mobile_store_compliance_override
            .get()
            .unwrap_or(cfg!(any(target_os = "ios", target_os = "android")))
    }
    pub fn is_mobile_store_billing_hidden_untracked(self) -> bool {
        self.mobile_store_compliance_override
            .get_untracked()
            .unwrap_or(cfg!(any(target_os = "ios", target_os = "android")))
    }
    // Opens Settings directly to `section` without inserting a ghost
    // `SettingsIndex` route underneath on mobile so a single back returns
    // directly to the caller (e.g. Me tab or Home).
    pub fn open_settings_section_direct(self, section: SettingsSection) {
        if section == SettingsSection::Billing && self.is_mobile_store_billing_hidden_untracked() {
            return;
        }
        dismiss_keyboard();
        batch(|| {
            self.support.rotate_hmac_confirm_open.set(false);
            self.developer_docs_open.set(false);
            self.dismiss_workspace_app_transient_overlays(false);
            self.settings_section.set(section);
            self.workspace_subview.set(None);
            self.clear_workspace_subview_ephemeral();
            self.mobile_settings_direct_detail.set(true);
            self.mobile_settings_detail_open.set(true);
            self.settings_open.set(true);
        });
        if section == SettingsSection::About {
            crate::live_api_ext::refresh_local_cache_size(self);
        }
    }
    // Atomically closes Settings (both Index and Detail) in a single batch so
    // `UINavigationController` performs at most one pop transition.
    pub fn close_settings(self) {
        batch(|| {
            self.workspace_subview.set(None);
            self.clear_workspace_subview_ephemeral();
            self.support.rotate_hmac_confirm_open.set(false);
            self.developer_docs_open.set(false);
            self.mobile_settings_direct_detail.set(false);
            self.mobile_settings_detail_open.set(false);
            self.settings_open.set(false);
        });
    }
    pub fn is_workspace_subview_busy_untracked(self) -> bool {
        match self.workspace_subview.get_untracked() {
            Some(WorkspaceOverviewSubView::Sso | WorkspaceOverviewSubView::WhiteLabel) => {
                self.sso_busy.get_untracked()
            }
            Some(WorkspaceOverviewSubView::Scim) => self.scim_busy.get_untracked(),
            None => false,
        }
    }
    pub(crate) fn clear_workspace_subview_ephemeral(self) {
        batch(|| {
            self.sso_oidc_client_secret.set(String::new());
            self.scim_last_created_token.set(None);
            self.scim_token_name_input.set(String::new());
        });
        crate::live_api_ext::reset_sso_form_signals_from_config(self);
    }
    pub fn dismiss_workspace_subview(self) -> bool {
        let Some(subview) = self.workspace_subview.get_untracked() else {
            return false;
        };
        if self.is_workspace_subview_busy_untracked() {
            return false;
        }
        self.workspace_subview.set(None);
        match subview {
            WorkspaceOverviewSubView::Sso | WorkspaceOverviewSubView::WhiteLabel => {
                self.sso_oidc_client_secret.set(String::new());
                crate::live_api_ext::reset_sso_form_signals_from_config(self);
            }
            WorkspaceOverviewSubView::Scim => {
                batch(|| {
                    self.scim_last_created_token.set(None);
                    self.scim_token_name_input.set(String::new());
                });
            }
        }
        true
    }
    // Unconditionally syncs `workspace_subview = None` and scrubs ephemeral secrets/drafts
    // (invoked by native NavStack `.on_dismiss` after a screen has already popped so Rust
    // route state can never desync from `UINavigationController`).
    pub fn force_dismiss_workspace_subview(self) {
        self.workspace_subview.set(None);
        self.clear_workspace_subview_ephemeral();
    }
    // Handles a single back action from mobile `SettingsDetail`: returns
    // to Workspace Overview when inside a Level-4 subview, directly to the
    // caller when opened via a shortcut, or back to `SettingsIndex` when
    // drilled down from the index.
    pub fn back_from_mobile_settings_detail(self) {
        self.support.rotate_hmac_confirm_open.set(false);
        if self.developer_docs_open.get_untracked() {
            self.developer_docs_open.set(false);
        } else if self.workspace_subview.with_untracked(Option::is_some) {
            let _ = self.dismiss_workspace_subview();
        } else if self.mobile_settings_direct_detail.get_untracked() {
            self.close_settings();
        } else {
            self.mobile_settings_detail_open.set(false);
        }
    }
    // Copies text to the system clipboard synchronously inside the current user gesture
    // (so closing an overlay, sheet, or context menu can never cancel the write, and Web
    // user-gesture activation is preserved) and reports the real result in a detached task.
    pub(crate) fn copy_text_with_toast(self, payload: String, ok_msg: String) {
        let write = set_clipboard_text(payload);
        live_api::spawn_app(async move {
            if matches!(write.await, nsh_core::element::ClipboardWrite::Failed) {
                self.show_toast(self.tr("toastCopyFailed"), OpsToastTone::Warning);
            } else {
                self.show_toast(ok_msg, OpsToastTone::Success);
            }
        });
    }

    // Validates and opens an external URL synchronously inside the current user gesture so
    // closing a sheet or menu never cancels the launch.
    pub(crate) fn open_safe_external_url(self, url: &str) {
        if url.is_empty() {
            return;
        }
        if oarchat_markdown::is_safe_link_url(url) {
            drop(open_url(url.to_string()));
        } else {
            self.show_toast(self.tr("errLinkUnsupportedScheme"), OpsToastTone::Warning);
        }
    }

    // Acquires a single-flight RAII guard while a native OS sheet/picker (`PHPicker`,
    // `UIDocumentPicker`, camera) is presenting or open, preventing double-tap or
    // cross-picker collisions that can corrupt iOS `_UISheetPresentationController`.
    pub fn try_acquire_native_picker_guard(self) -> Option<NativePickerGuard> {
        if self.native_picker_in_flight.get_untracked() {
            return None;
        }
        self.native_picker_in_flight.set(true);
        Some(NativePickerGuard {
            in_flight: self.native_picker_in_flight,
        })
    }

    // Pops the active mobile `NavStack` screen cleanly.
    // On iOS compact shell, delegates to native `UINavigationController::popViewControllerAnimated`
    // so the leaving screen's subviews stay intact during the slide animation and NSH's
    // `on_dismiss` cleans up route signals after the transition finishes (eliminating the
    // blank-white flash and duplicate/deferred transitions). Falls back directly to `fallback`
    // on non-iOS targets, wide shells, or when no native navigation stack is poppable.
    pub fn pop_mobile_screen(self, fallback: impl FnOnce() + 'static) {
        #[cfg(target_os = "ios")]
        {
            if self.viewport_flags_memo.get_untracked().is_compact_shell {
                let animated = !self.viewport.get_untracked().reduce_motion;
                let (tx, rx) = tokio::sync::oneshot::channel();
                oarchat_nshm::pop_native_navigation_screen(animated, move |outcome| {
                    let _ = tx.send(outcome);
                });
                live_api::spawn_app(async move {
                    if matches!(
                        rx.await,
                        Ok(oarchat_nshm::NativeNavPopOutcome::Unavailable) | Err(_)
                    ) {
                        fallback();
                    }
                });
                return;
            }
        }
        fallback();
    }
    pub fn toggle_later(self, msg_id: Uuid) {
        let prev_item = self.later_items.with_untracked(|items| items.iter().find(|m| m.id == msg_id).cloned());
        let prev_meta = self.later_meta.with_untracked(|m| m.get(&msg_id).cloned());
        let added = self.toggle_bookmark_list(msg_id, self.later_ids, self.later_items, false, "toastLaterAdded", "toastLaterRemoved");
        if self.is_live_connected_untracked() {
            live_api::toggle_live_later(self, msg_id, added, prev_item, prev_meta);
        }
    }
    pub fn remove_later(self, msg_id: Uuid) {
        let existed = self.later_ids.with_untracked(|ids| ids.contains(&msg_id))
            || self.later_items.with_untracked(|items| items.iter().any(|m| m.id == msg_id));
        if !existed {
            return;
        }
        let prev_item = self.later_items.with_untracked(|items| items.iter().find(|m| m.id == msg_id).cloned());
        let prev_meta = self.later_meta.with_untracked(|m| m.get(&msg_id).cloned());
        batch(|| {
            self.later_ids.update(|ids| { ids.remove(&msg_id); });
            self.later_items.update(|items| items.retain(|m| m.id != msg_id));
            self.later_meta.update(|meta| { meta.remove(&msg_id); });
            if matches!(self.overlay.get_untracked(), Some(ActiveOverlay::LaterActionSheet(id)) if id == msg_id) {
                self.overlay.set(None);
            }
        });
        self.toast_info("toastLaterRemoved");
        if self.is_live_connected_untracked() {
            live_api::toggle_live_later(self, msg_id, false, prev_item, prev_meta);
        }
    }
    pub fn later_meta_for(self, msg_id: Uuid) -> Option<LaterMeta> {
        self.later_meta.with(|m| m.get(&msg_id).cloned())
    }
    pub fn delete_message(self, msg_id: Uuid) {
        if self.is_live_restoring_untracked()
            || (self.live_mode.get_untracked() && !self.is_live_connected_untracked())
        {
            self.toast_restoring_or_offline();
            return;
        }
        let live_connected = self.is_live_connected_untracked();
        // In live connected mode, defer the durable SQLite delete tombstone until the server
        // confirms the DELETE (or broadcasts `WsServerEvent::MessageDeleted`) so a failed
        // request can roll back cleanly instead of hiding the message permanently on this device.
        let parent_id = self
            .messages
            .with_untracked(|all| all.iter().find(|m| m.id == msg_id).and_then(|m| m.parent_id));
        let mut deleted_meta: (Option<Uuid>, Vec<Uuid>) = (None, Vec::new());
        batch(|| {
            deleted_meta = self.remove_deleted_message_local(None, msg_id, None, None, false, !live_connected);
            set_defaults!(self.overlay, self.context_menu_message_id, self.image_context_menu_key, self.link_context_menu_key, self.hovered_message_id, self.hover_menu_open);
        });
        self.toast_info("deleteMessage");
        if live_connected {
            live_api::delete_live_message_with_parent(
                self,
                msg_id,
                deleted_meta.0,
                parent_id,
                deleted_meta.1,
            );
        }
    }
    pub fn apply_text_scale_local(self, scale: f32) {
        let c = scale.clamp(0.9, 1.3);
        let mut vp = self.viewport.get_untracked();
        if (vp.text_scale - c).abs() >= 0.001 {
            vp.text_scale = c;
            self.viewport.set(vp);
            set_font_scale(((c - 1.0).abs() >= 0.01).then_some(c));
        }
        if self.live_mode.get_untracked() {
            persist_text_scale(c);
        }
    }
    pub fn set_text_scale(self, scale: f32) {
        self.apply_text_scale_local(scale);
        crate::live_api_ext::sync_preferences(self);
    }
    pub fn apply_theme_preference_local(self, pref: ThemePreference) {
        if self.theme.get_untracked() != pref {
            self.theme.set(pref);
            set_color_scheme(match pref {
                ThemePreference::System => Appearance::System,
                ThemePreference::Light => Appearance::Light,
                ThemePreference::Dark => Appearance::Dark,
            });
        }
        if self.live_mode.get_untracked() {
            persist_theme_preference(pref);
        }
    }
    pub fn set_theme_preference(self, pref: ThemePreference) {
        self.apply_theme_preference_local(pref);
        crate::live_api_ext::sync_preferences(self);
    }
    pub fn apply_density_local(self, density: MessageDensity) {
        if self.density.get_untracked() != density {
            self.density.set(density);
        }
        if self.live_mode.get_untracked() {
            persist_message_density(density);
        }
    }
    pub fn set_message_density(self, density: MessageDensity) {
        self.apply_density_local(density);
        crate::live_api_ext::sync_preferences(self);
    }
    pub fn toggle_quick_theme(self) {
        self.set_theme_preference(if self.theme.get_untracked() == ThemePreference::Dark {
            ThemePreference::Light
        } else {
            ThemePreference::Dark
        });
    }
    pub fn set_notifications_enabled(self, enabled: bool) {
        self.desktop_notifications_enabled.set(enabled);
        crate::live_api_ext::sync_preferences(self);
        if enabled {
            crate::live_api_ext::request_os_notification_permission(self);
        }
    }
    pub fn set_screen_capture_protection(self, enabled: bool) {
        self.screen_capture_protection.set(enabled);
        if self.live_mode.get_untracked() {
            persist_screen_capture_protection(enabled);
        }
    }
    // Returns `true` when NSH 0.11 `WindowAttributes::capture` should be `false`
    // (excluding the window from macOS/Windows screenshots, recordings, and screen sharing):
    // - user enabled always-on Screen Capture Protection, OR
    // - Notebook recovery code is currently visible on screen, OR
    // - Notebook vault security/recovery dialogs are open, OR
    // - user is actively viewing an unlocked single-locked confidential E2EE note.
    pub fn is_screen_capture_blocked(self) -> bool {
        if self.screen_capture_protection.get() {
            return true;
        }
        if self.notebook.pending_recovery_code.with(Option::is_some) {
            return true;
        }
        if matches!(
            self.overlay.get(),
            Some(ActiveOverlay::NotebookSecurity | ActiveOverlay::NotebookForgotPassword)
        ) {
            return true;
        }
        if self.rail_view.get() == RailView::Notebook
            && let Some(nid) = self.notebook.active_note_id.get()
            && self
                .notebook
                .notes
                .with(|ns| ns.iter().any(|n| n.id == nid && n.is_locked && n.unlocked_in_session))
        {
            return true;
        }
        false
    }
    pub fn set_custom_shortcut(self, slot: CustomShortcutSlot, raw: &str) {
        let normalized = raw.trim().to_ascii_lowercase();
        let os = nsh_core::prelude::os();
        let apple = nsh_core::prelude::apple_keys();
        let val = if normalized.is_empty()
            || CustomShortcuts::same_keystroke(&normalized, slot.default_binding(), apple)
        {
            slot.default_binding().to_string()
        } else {
            if !CustomShortcuts::is_valid_binding(&normalized, os, apple) {
                return;
            }
            normalized
        };
        let next = self.custom_shortcuts.with_untracked(|cur| {
            let mut updated = cur.clone();
            let prev = cur.get(slot).to_string();
            for other in [
                CustomShortcutSlot::QuickSwitcher,
                CustomShortcutSlot::ToggleSidebar,
                CustomShortcutSlot::OpenSettings,
                CustomShortcutSlot::NewChannel,
            ] {
                if other != slot && CustomShortcuts::same_keystroke(updated.get(other), &val, apple)
                {
                    updated.set(other, prev.clone());
                }
            }
            updated.set(slot, val.clone());
            updated
        });
        self.custom_shortcuts.set(next.clone());
        if self.live_mode.get_untracked() {
            persist_custom_shortcuts(&next);
        }
    }
    pub fn reset_custom_shortcuts(self) {
        let def = CustomShortcuts::default();
        self.custom_shortcuts.set(def.clone());
        if self.live_mode.get_untracked() {
            persist_custom_shortcuts(&def);
        }
    }
    pub fn refresh_notification_permission(self) {
        if self.desktop_notifications_enabled.get_untracked() {
            crate::live_api_ext::check_os_notification_permission(self);
        }
    }
    pub fn set_channel_notify_level(self, channel_id: Uuid, level: &str) {
        if !matches!(level, "inherit" | "all" | "mentions" | "none") { return; }
        let mut prev = "inherit".to_string();
        self.channels.update(|chs| {
            if let Some(c) = chs.iter_mut().find(|c| c.id == channel_id) {
                prev = std::mem::replace(&mut c.notify_level, level.to_string());
            }
        });
        if level == "none"
            && self
                .external_channel_unread_counts
                .with_untracked(|m| m.contains_key(&channel_id))
        {
            self.external_channel_unread_counts.update(|m| {
                m.remove(&channel_id);
            });
        }
        self.channel_notify_menu_open.set(false);
        if self.is_live_connected_untracked() {
            live_api::update_channel_notification_preference(self, channel_id, level.to_string(), prev);
        }
    }
    pub fn set_focus_until(self, until: Option<DateTime<Utc>>, sync: bool) {
        let valid_until = until.filter(|dt| *dt > Utc::now());
        let next = FocusModeState { active: valid_until.is_some(), until: valid_until };
        if self.focus_mode.get_untracked() != next {
            self.focus_mode.set(next);
        }
        crate::live_api_ext::arm_focus_expiry_timer(self, valid_until);
        if sync { crate::live_api_ext::sync_preferences(self); }
    }
    pub fn set_focus_duration_mins(self, minutes: i64) {
        if minutes > 0 {
            self.set_focus_until(Some(Utc::now() + chrono::Duration::minutes(minutes)), true);
        } else {
            self.clear_focus();
        }
    }
    pub fn set_focus_until_tomorrow(self) {
        self.set_focus_until(Some(FocusModeState::until_tomorrow_local(Utc::now())), true);
    }
    pub fn clear_focus(self) {
        self.focus_timer_gen.with(|g| *g = g.wrapping_add(1));
        self.focus_mode.set(FocusModeState { active: false, until: None });
        crate::live_api_ext::sync_preferences(self);
    }
    pub fn toggle_sidebar_focus(self) {
        if self.focus_mode.with_untracked(|f| f.active) {
            self.clear_focus();
        } else {
            self.focus_timer_gen.with(|g| *g = g.wrapping_add(1));
            self.focus_mode.set(FocusModeState { active: true, until: None });
        }
    }
    pub fn set_quiet_hours(self, next: QuietHours) {
        self.quiet_hours.set(next);
        crate::live_api_ext::sync_preferences(self);
    }
    pub fn set_enter_to_send(self, enter: bool) {
        self.enter_to_send.set(enter);
        crate::live_api_ext::sync_preferences(self);
    }
    pub fn set_link_previews_enabled(self, enabled: bool) {
        self.link_previews_enabled.set(enabled);
        crate::live_api_ext::sync_preferences(self);
    }
    pub fn set_privacy_show_online(self, enabled: bool) {
        self.privacy_show_online.set(enabled);
        let self_uid = self.current_user_id.get_untracked().or_else(|| {
            let name = self.current_user_name.get_untracked();
            self.members
                .with_untracked(|ms| ms.iter().find(|m| m.display_name == name).map(|m| m.id))
        });
        if let Some(uid) = self_uid
            && (!enabled
                || !self.is_live_connected_untracked()
                || self.ws_connected.get_untracked())
        {
            self.set_user_online(uid, enabled);
        }
        crate::live_api_ext::sync_preferences(self);
    }
    pub fn set_privacy_typing_indicators(self, enabled: bool) {
        self.privacy_typing_indicators.set(enabled);
        crate::live_api_ext::sync_preferences(self);
    }
    pub fn apply_client_config(self, cfg: &oarchat_protocol::models::ClientConfigResponse) {
        let norm_url = |raw: Option<&String>| -> Option<String> {
            raw.map(|s| s.trim())
                .filter(|s| !s.is_empty() && oarchat_markdown::is_safe_link_url(s))
                .map(ToOwned::to_owned)
        };
        let tos = norm_url(cfg.tos_url.as_ref());
        let privacy = norm_url(cfg.privacy_url.as_ref());
        let banner = cfg.drain_mode.then(|| {
            cfg.maintenance_banner
                .clone()
                .unwrap_or_else(|| self.tr("maintenanceDefaultBanner"))
        });
        batch(|| {
            self.maintenance_banner.set(banner);
            self.client_tos_url.set(tos);
            self.client_privacy_url.set(privacy);
            self.demo_enabled.set(cfg.demo_enabled);
            self.demo_sandbox_mode.set(cfg.demo_sandbox_mode);
            let hrs = if cfg.demo_reset_interval_hours > 0 {
                cfg.demo_reset_interval_hours
            } else {
                4
            };
            self.demo_reset_interval_hours.set(hrs);
            self.apply_messaging_limits(&cfg.messaging_limits);
        });
    }
    pub fn clear_local_cache_in_memory(self) {
        let own_avatar = self
            .current_user_avatar_url
            .with_untracked(|u| parse_avatar_file_id(u.as_deref()));
        self.bump_cache_generation();
        batch(|| {
            if let Some(keep_fid) = own_avatar {
                self.resolved_file_urls
                    .retain_with(|(fid, _), _| *fid == keep_fid, |u| {
                        revoke_blob_url_if_needed(u.as_str())
                    });
                self.resolved_avatar_urls
                    .retain_with(|fid, _| *fid == keep_fid, |u| {
                        revoke_blob_url_if_needed(u.as_str())
                    });
                self.direct_url_expiries
                    .with(|m| m.retain(|(fid, _), _| *fid == keep_fid));
            } else {
                self.resolved_file_urls
                    .clear_with(|u| revoke_blob_url_if_needed(u.as_str()));
                self.resolved_avatar_urls
                    .clear_with(|u| revoke_blob_url_if_needed(u.as_str()));
                self.direct_url_expiries.with(HashMap::clear);
            }
            self.file_url_inflight.with(HashSet::clear);
            self.file_url_negative_cache.with(TtlKeySet::clear);
            self.avatar_auto_retry_counts.with(HashMap::clear);
            self.avatar_retry_timer_armed.replace(false);
            self.media_active_count.replace(0);
            self.media_queue.with(VecDeque::clear);
            self.pending_live_media_resolutions.with(HashMap::clear);
            self.thumbhash_srcs.clear();
            self.resolved_media_dimensions.clear();
            self.video_poster_settled.clear();
            self.thumbhash_inflight.with(HashSet::clear);
            self.thumbhash_negative_cache.with(FifoSet::clear);
            self.thumbhash_queue.with(VecDeque::clear);
            self.thumbhash_drain_scheduled.replace(false);
            self.parsed_markdown_cache.clear();
            self.link_previews.clear_with(|p| {
                if let Some(ref img) = p.image_url {
                    revoke_blob_url_if_needed(img);
                }
                if let Some(ref av) = p.avatar_url {
                    revoke_blob_url_if_needed(av);
                }
            });
            self.unfurl_inflight.set(HashSet::new());
            self.unfurl_negative_cache.with(TtlKeySet::clear);
            self.unfurl_image_backoff.with(TtlKeySet::clear);
            self.unfurl_active_count.replace(0);
            self.unfurl_queue.with(VecDeque::clear);
            self.link_preview_remote_images.with(HashMap::clear);
            self.link_preview_remote_avatars.with(HashMap::clear);
            self.unfurl_image_inflight.with(HashSet::clear);
            self.unfurl_avatar_inflight.with(HashSet::clear);
            self.unfurl_image_active_count.replace(0);
            self.unfurl_image_queue.with(VecDeque::clear);
            self.inline_snippet_previews.set(HashMap::new());
            self.inline_snippet_inflight.with(HashSet::clear);
            self.local_snippet_bodies.with(HashMap::clear);
            self.collapsed_link_previews.set(HashSet::new());
            self.qr_svg_cache.with(ByteBoundedLru::clear);
            self.recent_channel_lru.with(VecDeque::clear);
            let _ = self.begin_file_preview_request();
            if self.web_share_ready_bytes.with_untracked(Option::is_some) {
                self.web_share_ready_bytes.set(None);
            }
            if self.is_live_connected_untracked() {
                self.messages.update(|msgs| msgs.retain(|m| m.pending_outbox));
            }
        });
    }
    pub(crate) fn finish_clear_local_cache_outcome(
        self,
        res: Result<(), String>,
        is_live: bool,
        active_ch: Uuid,
    ) {
        self.advanced_clearing_cache.set(false);
        if is_live {
            if !active_ch.is_nil() {
                live_api::fetch_channel_messages(self, active_ch, None);
            }
            let thread_visible = self.right_panel.get_untracked() == RightPanel::Thread
                || self.rail_view.get_untracked() == RailView::Threads;
            if thread_visible && let Some(root_id) = self.active_thread_root_id.get_untracked() {
                let thread_ch = self
                    .threads_list
                    .with_untracked(|tl| tl.iter().find(|m| m.id == root_id).map(|m| m.channel_id))
                    .unwrap_or(active_ch);
                if !thread_ch.is_nil() {
                    live_api::fetch_thread_replies(self, root_id, thread_ch);
                }
            }
        }
        match res {
            Ok(()) => {
                self.local_cache_size_bytes.set(Some(0));
                self.toast_ok("settingsAdvancedClearCacheDone");
            }
            Err(_) => self.toast_err("settingsAdvancedClearCacheFailed"),
        }
    }
    pub fn execute_clear_local_cache(self) {
        if self.advanced_clearing_cache.get_untracked() {
            return;
        }
        self.advanced_clearing_cache.set(true);
        self.clear_local_cache_in_memory();
        let live_mode = self.live_mode.get_untracked();
        let is_local_demo = self.local_demo_active.get_untracked();
        let sgen = crate::local_cache::current_session_generation();
        let engine_data_dir = crate::live_api_ext::capture_engine_data_dir();
        live_api::spawn_app(async move {
            let db_res = if live_mode {
                crate::local_cache::clear_message_cache_async().await
            } else {
                Ok(())
            };
            let media_res = if is_local_demo {
                Ok(())
            } else {
                crate::live_api_ext::purge_private_media_caches_async(engine_data_dir).await
            };
            let res = db_res.and(media_res);
            if crate::local_cache::current_session_generation() != sgen {
                self.advanced_clearing_cache.set(false);
                return;
            }
            let active_ch = self.active_channel_id.get_untracked();
            let is_live = self.is_live_connected_untracked();
            self.finish_clear_local_cache_outcome(res, is_live, active_ch);
        });
    }
    pub fn open_create_channel(self, category_id: Option<Uuid>) { batch(|| { set_defaults!(self.new_channel_name, self.new_channel_topic, self.new_channel_private, self.new_channel_member_ids, self.new_channel_member_query); self.new_channel_category_id.set(category_id); self.overlay.set(Some(ActiveOverlay::CreateChannel)); }); }
    pub fn open_channel_settings(self, channel_id: Uuid) { if !channel_id.is_nil() { if self.channels.with_untracked(|chs| chs.iter().find(|c| c.id == channel_id).is_some_and(|c| c.kind == "dm")) { self.set_right_panel_adaptive(RightPanel::ChannelSettings); } else { self.overlay.set(Some(ActiveOverlay::ChannelSettings(channel_id))); } } }
    pub(crate) fn clear_active_workspace_view_state(self) { let own = self.current_user_avatar_url.with_untracked(|u| parse_avatar_file_id(u.as_deref())); batch(|| self.reset_workspace_data_and_caches(own)); }
    pub fn open_command_palette(self) { batch(|| { set_defaults!(self.workspace_menu_open, self.channel_notify_menu_open, self.apps_switcher_menu_open, self.apps_rail_popover_open); self.apps_mobile_sheet_app.set(None); self.reset_command_palette(true); }); }
    pub fn open_command_palette_in_channel(self, channel_id: Uuid) {
        batch(|| {
            set_defaults!(self.workspace_menu_open, self.channel_notify_menu_open, self.apps_switcher_menu_open, self.apps_rail_popover_open);
            self.apps_mobile_sheet_app.set(None);
            self.reset_command_palette(true);
            if !channel_id.is_nil() {
                self.command_channel_filter.set(Some(channel_id));
            }
        });
    }
    pub fn close_command_palette(self) { batch(|| self.reset_command_palette(false)); }
    pub fn toggle_command_palette(self) { if self.command_palette_open.get_untracked() { self.close_command_palette(); } else { self.open_command_palette(); } }
    pub fn merged_threads(self) -> Vec<ChatMessageItem> { let seed = self.threads_list.with(|tl| tl.iter().cloned().map(Some).collect()); self.merge_messages_with_live(seed, |m| m.parent_id.is_none(), |m| m.reply_count > 0) }
    pub fn merged_pinned_for_channel(self, channel_id: Uuid) -> Vec<ChatMessageItem> { let seed = self.pinned_items.with(|items| items.iter().filter(|m| m.channel_id == channel_id).cloned().map(Some).collect()); self.merge_messages_with_live(seed, |m| m.channel_id == channel_id, |m| m.pinned) }
    pub fn resolve_member_for_sender(self, sender_id: Option<Uuid>, sender_name: &str) -> Option<MemberItem> { self.member_index_memo.with(|idx| idx.resolve(sender_id, sender_name).map(|a| (**a).clone())) }
    pub fn resolve_member_for_sender_untracked(self, sender_id: Option<Uuid>, sender_name: &str) -> Option<MemberItem> { self.member_index_memo.with_untracked(|idx| idx.resolve(sender_id, sender_name).map(|a| (**a).clone())) }
    pub fn open_member_profile(self, sender_id: Option<Uuid>, sender_name: &str) {
        if let Some(m) = self.resolve_member_for_sender_untracked(sender_id, sender_name) {
            dismiss_keyboard();
            let live_av = self.resolve_user_avatar_ref_untracked(
                Some(m.id),
                &m.display_name,
                m.avatar_url.as_deref(),
            );
            if let Some(fid) = parse_avatar_file_id(live_av.as_deref())
                && self.resolved_avatar_urls.get_untracked(&fid).is_none()
            {
                live_api::resolve_avatar_media_url_priority(self, fid, true);
            }
            self.trigger_haptic(nsh_core::Haptic::Selection);
            self.overlay.set(Some(ActiveOverlay::MemberProfile(m.id)));
        }
    }
    pub fn channel_category_id_for(self, channel_id: Uuid) -> Option<Uuid> { self.channels.with(|chs| self.channel_categories.with(|cats| resolve_category_id_in_slices(chs, cats, channel_id))) }
    pub fn channel_category_id_for_untracked(self, channel_id: Uuid) -> Option<Uuid> { self.channels.with_untracked(|chs| self.channel_categories.with_untracked(|cats| resolve_category_id_in_slices(chs, cats, channel_id))) }
    pub fn mark_code_block_copied(self, block_key: String) { let k = block_key.clone(); self.copied_code_block_ids.update(|s| { s.insert(block_key); }); spawn_delayed(1500, move || { if self.copied_code_block_ids.with_untracked(|s| s.contains(&k)) { self.copied_code_block_ids.update(|c| { c.remove(&k); }); } }); }
    pub fn trigger_message_highlight(self, message_id: Uuid) { let ns = self.highlight_seq.get_untracked().wrapping_add(1); self.highlight_seq.set(ns); self.highlighted_message_id.set(Some(message_id)); spawn_delayed(2400, move || { if self.highlight_seq.get_untracked() == ns && self.highlighted_message_id.get() == Some(message_id) { self.highlighted_message_id.set(None); } }); }
    pub fn find_message_body_untracked(self, message_id: Uuid) -> Option<String> {
        if let Some(body) = self.messages.with_untracked(|l| l.iter().find(|m| m.id == message_id).map(|m| m.body.clone())) {
            return Some(body);
        }
        for sig in [self.threads_list, self.pinned_items, self.saved_items, self.later_items, self.mentions_list] {
            if let Some(body) = sig.with_untracked(|l| l.iter().find(|m| m.id == message_id).map(|m| m.body.clone())) {
                return Some(body);
            }
        }
        None
    }
    pub fn start_inline_edit(self, message_id: Uuid, body: String) {
        self.start_inline_edit_in_scope(message_id, body, false);
    }
    pub fn start_inline_edit_in_scope(self, message_id: Uuid, body: String, in_thread: bool) {
        let orig = self.find_message_body_untracked(message_id).unwrap_or_else(|| body.clone());
        batch(|| {
            if self.editing_message_id.get_untracked().is_some() {
                self.cancel_editing_in_composer();
            }
            if self.thread_editing_message_id.get_untracked().is_some() {
                self.cancel_thread_editing();
            }
            set_defaults!(self.context_menu_message_id, self.image_context_menu_key, self.link_context_menu_key, self.hover_menu_open, self.inline_edit_composing);
            self.inline_edit_in_thread.set(in_thread);
            self.inline_edit_original_body.set(orig);
            self.inline_edit_draft.set(body);
            self.inline_editing_message_id.set(Some(message_id));
        });
    }
    pub fn start_composer_edit(self, message_id: Uuid, body: String) {
        let orig = self.find_message_body_untracked(message_id).unwrap_or_else(|| body.clone());
        batch(|| {
            set_defaults!(
                self.context_menu_message_id, self.image_context_menu_key, self.link_context_menu_key, self.hover_menu_open,
                self.composer_preview_mode, self.composer_emoji_open, self.composer_plus_menu_open,
                self.composer_mention_manual_open,
            );
            self.cancel_inline_edit();
            if self.editing_message_id.get_untracked().is_none() {
                let prev = (
                    self.composer_draft.get_untracked(),
                    self.composer_mentions.get_untracked(),
                    self.composer_large_paste.get_untracked(),
                );
                self.stashed_pre_edit_draft.set(Some(prev));
            }
            let caret_u16 = body.encode_utf16().count();
            self.editing_original_body.set(orig);
            self.editing_message_id.set(Some(message_id));
            self.composer_draft.set(body);
            self.composer_mentions.set(Vec::new());
            self.composer_large_paste.set(None);
            self.composer_selection.set((caret_u16, caret_u16));
        });
        let _ = self.dispatch_composer_editor_action(ComposerEditorAction::Focus);
    }
    pub fn start_thread_composer_edit(self, message_id: Uuid, body: String) {
        let orig = self.find_message_body_untracked(message_id).unwrap_or_else(|| body.clone());
        batch(|| {
            set_defaults!(
                self.context_menu_message_id, self.context_menu_in_thread, self.image_context_menu_key, self.link_context_menu_key, self.hover_menu_open,
                self.thread_emoji_open, self.emoji_picker_for_thread, self.thread_mention_manual_open,
            );
            self.cancel_inline_edit();
            if self.thread_editing_message_id.get_untracked().is_none() {
                self.stashed_thread_pre_edit_draft.set(Some(self.thread_reply_draft.get_untracked()));
            }
            self.thread_editing_original_body.set(orig);
            self.thread_editing_message_id.set(Some(message_id));
            self.thread_reply_draft.set(body);
        });
    }
    pub fn cancel_thread_editing(self) {
        let stashed = self.stashed_thread_pre_edit_draft.get_untracked();
        batch(|| {
            set_defaults!(
                self.thread_editing_message_id,
                self.thread_editing_original_body,
                self.stashed_thread_pre_edit_draft,
                self.thread_composing,
            );
            self.thread_reply_draft.set(stashed.unwrap_or_default());
        });
    }
    // Platform-aware entry point for editing a message:
    // - Desktop (`!is_touch_or_compact`): in-place inline editor on the exact message row (main chat or thread panel).
    // - Mobile (`is_touch_or_compact`): docked in the bottom composer (main chat or thread composer) above the keyboard, preserving any prior unsent draft.
    pub fn start_edit_message(self, message_id: Uuid, in_thread: bool) {
        let Some(body) = self.find_message_body_untracked(message_id) else {
            return;
        };
        let vf = self.viewport_flags_memo.get_untracked();
        if vf.is_touch_or_compact {
            let thread_ctx = in_thread
                || (self.right_panel.get_untracked() == RightPanel::Thread
                    && self.active_thread_root_id.get_untracked().is_some_and(|rid| {
                        rid == message_id
                            || self.messages.with_untracked(|ms| {
                                ms.iter().any(|m| m.id == message_id && m.parent_id == Some(rid))
                            })
                    }));
            if thread_ctx {
                self.start_thread_composer_edit(message_id, body);
            } else {
                self.start_composer_edit(message_id, body);
            }
        } else {
            self.start_inline_edit_in_scope(message_id, body, in_thread);
        }
    }
    // Quick-edit shortcut (`ArrowUp` in empty desktop composer): edits the current user's latest editable message in the active channel.
    pub fn start_edit_last_own_message(self) -> bool {
        let cid = self.active_channel_id.get_untracked();
        if cid.is_nil() {
            return false;
        }
        let target = self.active_channel_messages_memo.with_untracked(|items| {
            items
                .iter()
                .rev()
                .find(|m| !m.pending_outbox && crate::message_stream::can_modify_message(self, m))
                .map(|m| m.id)
        });
        let Some(mid) = target else {
            return false;
        };
        self.start_edit_message(mid, false);
        true
    }
    pub fn commit_inline_edit(self) {
        if !self.inline_edit_composing.get_untracked()
            && let Some(mid) = self.inline_editing_message_id.get_untracked()
        {
            let raw = self.inline_edit_draft.get_untracked();
            let next = oarchat_markdown::close_unclosed_code_block_if_needed(raw.trim());
            if next.is_empty() {
                return;
            }
            let max_chars = self.effective_max_message_chars_untracked();
            if next.chars().count() > max_chars {
                let max_s = format_grouped_usize(max_chars);
                self.show_toast(
                    self.tr_args("composerOverLimitToast", &[("max", &max_s)]),
                    OpsToastTone::Warning,
                );
                return;
            }
            let orig_raw = self.find_message_body_untracked(mid)
                .unwrap_or_else(|| self.inline_edit_original_body.get_untracked());
            let orig_norm = oarchat_markdown::close_unclosed_code_block_if_needed(orig_raw.trim());
            if next == orig_norm {
                batch(|| self.cancel_inline_edit());
                return;
            }
            if self.is_live_restoring_untracked() {
                self.toast_restoring_or_offline();
                return;
            }
            batch(|| self.cancel_inline_edit());
            self.edit_message_body(mid, next);
        }
    }
    pub fn cancel_inline_edit(self) {
        set_defaults!(
            self.inline_editing_message_id,
            self.inline_edit_draft,
            self.inline_edit_original_body,
            self.inline_edit_composing,
            self.inline_edit_in_thread,
        );
    }
    pub(crate) fn evaluate_incoming_msg_notification(
        self,
        now: DateTime<Utc>,
        ch_notify_level: ChannelNotifyLevel,
        is_mention: bool,
        focused: bool,
        parent_id: Option<Uuid>,
    ) -> NotificationDecision {
        let policy = NotificationPolicy {
            focus_mode: self.focus_mode.get_untracked(),
            quiet_hours: self.quiet_hours.get_untracked(),
            allow_direct_mentions_in_focus: false,
        };
        let followed_thread = parent_id.is_some_and(|pid| self.is_thread_followed_untracked(pid));
        policy.evaluate_full(now, ch_notify_level, is_mention, focused, followed_thread)
    }
    pub(crate) fn incoming_message_is_focused(
        self,
        is_active_ch: bool,
        parent_id: Option<Uuid>,
        app_active: bool,
        desktop_window_focused: bool,
    ) -> bool {
        if !app_active || !desktop_window_focused || self.settings_open.get_untracked() {
            return false;
        }
        if let Some(pid) = parent_id {
            self.active_thread_root_id.get_untracked() == Some(pid)
                && (self.right_panel.get_untracked() == RightPanel::Thread
                    || self.rail_view.get_untracked() == RailView::Threads)
        } else {
            let is_compact = self.viewport_flags_memo.get_untracked().is_compact_shell;
            is_active_ch
                && self.rail_view.get_untracked() == RailView::Home
                && (!is_compact || self.mobile_chat_open.get_untracked())
        }
    }
    pub(crate) fn format_desktop_notification_payload(
        locale: Locale,
        sender_name: &str,
        ch_meta: (&str, bool, bool),
        body_preview: &str,
        atts: &[AttachmentItem],
        meeting_title: Option<&str>,
    ) -> (String, String) {
        let (ch_name, is_dm, is_group_dm) = ch_meta;
        let title = if ch_name.is_empty() || (is_dm && !is_group_dm) {
            sender_name.to_string()
        } else if is_group_dm {
            format!("{sender_name} · {ch_name}")
        } else {
            format!("{sender_name} · #{ch_name}")
        };
        let trimmed = body_preview.trim();
        let preview = if !trimmed.is_empty() {
            trimmed.chars().take(120).collect()
        } else if let Some(att) = atts.first() {
            let mime = att.mime.to_ascii_lowercase();
            let label = if mime.starts_with("image/") {
                oarchat_i18n::t(locale, "fileImageLabel")
            } else if mime.starts_with("video/") {
                oarchat_i18n::t(locale, "fileVideoLabel")
            } else if mime.starts_with("audio/") {
                oarchat_i18n::t(locale, "fileAudioLabel")
            } else {
                oarchat_i18n::t(locale, "auditTagFile")
            };
            if !mime.starts_with("image/")
                && !mime.starts_with("video/")
                && !mime.starts_with("audio/")
                && !att.name.trim().is_empty()
            {
                format!("[{label}] {}", att.name.trim())
            } else {
                format!("[{label}]")
            }
        } else if let Some(mt) = meeting_title.map(str::trim).filter(|s| !s.is_empty()) {
            mt.chars().take(120).collect()
        } else {
            String::new()
        };
        (title, preview)
    }
    pub(crate) fn next_jump_context_req_seq(self) -> u64 {
        self.jump_context_req_seq.with(|s| {
            *s = s.wrapping_add(1);
            *s
        })
    }
    pub(crate) fn is_latest_jump_context_req(self, seq: u64) -> bool {
        self.jump_context_req_seq.with(|s| *s == seq)
    }
    pub(crate) fn invalidate_jump_context_requests(self) {
        let _ = self.next_jump_context_req_seq();
    }
    pub fn record_notification_click_target(
        self,
        notif_id: String,
        channel_id: Uuid,
        parent_id: Option<Uuid>,
        message_id: Uuid,
    ) {
        let ws_id = self.active_workspace_id.get_untracked();
        self.record_notification_click_target_in_workspace(
            notif_id, ws_id, channel_id, parent_id, message_id,
        );
    }
    pub fn record_notification_click_target_in_workspace(
        self,
        notif_id: String,
        workspace_id: Uuid,
        channel_id: Uuid,
        parent_id: Option<Uuid>,
        message_id: Uuid,
    ) {
        self.notification_click_targets.with(|q| {
            q.retain(|(id, _, _, _, _)| id != &notif_id);
            q.push_back((notif_id, workspace_id, channel_id, parent_id, message_id));
            while q.len() > 128 {
                q.pop_front();
            }
        });
    }
    fn navigate_to_notification_target(
        self,
        channel_id: Uuid,
        parent_id: Option<Uuid>,
        message_id: Uuid,
    ) {
        self.pending_support_deep_link.replace(None);
        self.support.dismiss_all_popovers();
        self.support.mobile_chat_open.set(false);
        self.dismiss_workspace_app_transient_overlays(true);
        if let Some(root_id) = parent_id {
            let need_switch = self.active_channel_id.get_untracked() != channel_id;
            batch(|| {
                set_defaults!(
                    self.overlay,
                    self.command_palette_open,
                    self.settings_open,
                    self.mobile_settings_detail_open,
                    self.mobile_settings_direct_detail,
                    self.workspace_menu_open,
                    self.channel_notify_menu_open,
                    self.pad_sidebar_drawer_open,
                    self.context_menu_message_id,
                    self.image_context_menu_key,
                    self.link_context_menu_key,
                    self.composer_emoji_open,
                    self.thread_emoji_open,
                );
                self.rail_view.set(RailView::Home);
                if need_switch {
                    self.select_channel_for_jump(channel_id);
                }
                if self.viewport_flags_memo.get_untracked().is_compact_shell {
                    self.mobile_chat_open.set(true);
                }
                self.open_thread(root_id);
                self.thread_scroll_to_message_request.set(Some(message_id));
                self.trigger_message_highlight(message_id);
            });
        } else if message_id.is_nil() {
            batch(|| {
                set_defaults!(
                    self.overlay,
                    self.command_palette_open,
                    self.settings_open,
                    self.mobile_settings_detail_open,
                    self.mobile_settings_direct_detail,
                    self.workspace_menu_open,
                    self.channel_notify_menu_open,
                    self.pad_sidebar_drawer_open,
                    self.context_menu_message_id,
                    self.image_context_menu_key,
                    self.link_context_menu_key,
                    self.composer_emoji_open,
                    self.thread_emoji_open,
                );
                self.rail_view.set(RailView::Home);
                self.select_channel_for_jump(channel_id);
                if self.viewport_flags_memo.get_untracked().is_compact_shell {
                    self.mobile_chat_open.set(true);
                }
            });
            crate::live_api_ext::mark_channel_read_live(self, channel_id);
        } else {
            self.jump_to_message(channel_id, message_id);
        }
    }
    pub(crate) fn consume_pending_notification_jump_if_ready(self) -> bool {
        let Some((target_ws_id, channel_id, parent_id, message_id)) =
            self.pending_notification_jump.with(|slot| *slot)
        else {
            return false;
        };
        let cur_ws = self.active_workspace_id.get_untracked();
        if !target_ws_id.is_nil() && cur_ws != target_ws_id {
            let ws_exists = self
                .workspaces
                .with_untracked(|ws| ws.iter().any(|w| w.id == target_ws_id));
            if ws_exists {
                self.switch_workspace_auto(target_ws_id);
            }
            if self.active_workspace_id.get_untracked() != target_ws_id {
                return false;
            }
        }
        if !self
            .channels
            .with_untracked(|chs| chs.iter().any(|c| c.id == channel_id))
        {
            // Push Relay / UnifiedPush carries `support_session_id` inside `channel_id` to
            // preserve the strict ID-only relay schema. Never hijack unknown UUIDs solely because
            // channels are non-empty (which could preempt a brand-new DM/private channel); only
            // route to Live Support once confirmed in `support.sessions`, triggering at most one
            // parallel `fetch_support_sessions` probe per unknown UUID.
            if self
                .support
                .sessions
                .with_untracked(|list| list.iter().any(|s| s.id == channel_id))
            {
                self.pending_notification_jump.with(|slot| *slot = None);
                return self.handle_support_push_deep_link(
                    if target_ws_id.is_nil() {
                        self.active_workspace_id.get_untracked()
                    } else {
                        target_ws_id
                    },
                    channel_id,
                );
            }
            if self.support.is_entry_visible_untracked()
                && !self.support.loading_sessions.get_untracked()
                && self.support.probed_push_session_id.get_untracked() != Some(channel_id)
            {
                self.support.probed_push_session_id.set(Some(channel_id));
                crate::support_api::fetch_support_sessions(self);
            }
            return false;
        }
        self.pending_notification_jump.with(|slot| *slot = None);
        self.navigate_to_notification_target(channel_id, parent_id, message_id);
        true
    }
    pub(crate) fn consume_pending_support_deep_link_if_ready(self) -> bool {
        let Some((target_ws_id, session_id)) =
            self.pending_support_deep_link.with(|slot| *slot)
        else {
            return false;
        };
        if self.auth_stage.get_untracked() != AuthStage::Authenticated
            || self.is_live_restoring_untracked()
        {
            return false;
        }
        let cur_ws = self.active_workspace_id.get_untracked();
        if !target_ws_id.is_nil() && cur_ws != target_ws_id {
            let ws_exists = self
                .workspaces
                .with_untracked(|ws| ws.iter().any(|w| w.id == target_ws_id));
            if ws_exists {
                self.switch_workspace_auto(target_ws_id);
            }
            if self.active_workspace_id.get_untracked() != target_ws_id {
                return false;
            }
        }
        self.pending_support_deep_link.replace(None);
        let is_compact = self.viewport_flags_memo.get_untracked().is_compact_shell;
        batch(|| {
            if self.settings_open.get_untracked() {
                self.close_settings();
            }
            if self.command_palette_open.get_untracked() {
                self.close_command_palette();
            }
            set_defaults!(
                self.overlay,
                self.command_palette_filter_menu_open,
                self.workspace_menu_open,
                self.channel_notify_menu_open,
                self.pad_sidebar_drawer_open,
                self.composer_plus_menu_open,
                self.composer_emoji_open,
                self.thread_emoji_open,
                self.emoji_picker_for_thread,
                self.hover_menu_open,
                self.context_menu_message_id,
                self.context_menu_in_thread,
                self.image_context_menu_key,
                self.link_context_menu_key,
                self.reaction_picker_anchor,
            );
            self.notebook.close_popovers();
            self.right_panel.set(RightPanel::None);
            self.mobile_chat_open.set(false);
            self.support.dismiss_all_popovers();
            self.dismiss_workspace_app_transient_overlays(true);
            self.rail_view.set(RailView::Support);
        });
        crate::support_api::select_support_session(self, session_id, is_compact);
        crate::support_api::fetch_support_sessions(self);
        true
    }
    pub fn handle_support_push_deep_link(self, workspace_id: Uuid, session_id: Uuid) -> bool {
        if workspace_id.is_nil() || session_id.is_nil() {
            return false;
        }
        self.pending_notification_jump.replace(None);
        self.pending_support_deep_link
            .replace(Some((workspace_id, session_id)));
        let _ = self.consume_pending_support_deep_link_if_ready();
        true
    }
    // Routes a push notification tap (Android FCM / iOS APNs) directly to the
    // target `(workspace_id, channel_id, optional message_id)`. When invoked on
    // cold start before auth or workspace hydration finishes, queues the jump in
    // `pending_notification_jump` so `consume_pending_notification_jump_if_ready`
    // completes navigation as soon as the workspace and channel list load.
    pub fn handle_push_deep_link(
        self,
        workspace_id: Uuid,
        channel_id: Uuid,
        message_id: Option<Uuid>,
    ) -> bool {
        if workspace_id.is_nil() || channel_id.is_nil() {
            return false;
        }
        self.pending_support_deep_link.replace(None);
        let msg_id = message_id.unwrap_or_else(Uuid::nil);
        if self.auth_stage.get_untracked() != AuthStage::Authenticated {
            self.pending_notification_jump
                .replace(Some((workspace_id, channel_id, None, msg_id)));
            return true;
        }
        let cur_ws = self.active_workspace_id.get_untracked();
        if cur_ws != workspace_id {
            let ws_exists = self
                .workspaces
                .with_untracked(|ws| ws.iter().any(|w| w.id == workspace_id));
            if !ws_exists {
                self.pending_notification_jump
                    .replace(Some((workspace_id, channel_id, None, msg_id)));
                return true;
            }
            self.switch_workspace_auto(workspace_id);
            if self
                .channels
                .with_untracked(|chs| chs.iter().any(|c| c.id == channel_id))
            {
                self.pending_notification_jump.replace(None);
                self.navigate_to_notification_target(channel_id, None, msg_id);
            } else {
                self.pending_notification_jump
                    .replace(Some((workspace_id, channel_id, None, msg_id)));
            }
            return true;
        }
        if !self
            .channels
            .with_untracked(|chs| chs.iter().any(|c| c.id == channel_id))
        {
            // Push Relay wakes carry `support_session_id` inside `channel_id`. Confirm against
            // loaded support sessions or trigger a parallel fetch when already on this workspace.
            if self
                .support
                .sessions
                .with_untracked(|list| list.iter().any(|s| s.id == channel_id))
            {
                return self.handle_support_push_deep_link(workspace_id, channel_id);
            }
            self.pending_notification_jump
                .replace(Some((workspace_id, channel_id, None, msg_id)));
            if self.support.is_entry_visible_untracked()
                && !self.support.loading_sessions.get_untracked()
            {
                self.support.probed_push_session_id.set(Some(channel_id));
                crate::support_api::fetch_support_sessions(self);
            }
            return true;
        }
        self.pending_notification_jump.replace(None);
        self.navigate_to_notification_target(channel_id, None, msg_id);
        true
    }
    pub fn handle_notification_press(self, notif_id: &str) -> bool {
        if self.auth_stage.get_untracked() != AuthStage::Authenticated {
            return false;
        }
        let target = self.notification_click_targets.with(|q| {
            q.iter()
                .rev()
                .find(|(id, _, _, _, _)| id == notif_id)
                .map(|(_, ws, ch, parent, msg)| (*ws, *ch, *parent, *msg))
        });
        let Some((target_ws_id, channel_id, parent_id, message_id)) = target else {
            return false;
        };
        if channel_id.is_nil() {
            return false;
        }
        self.pending_support_deep_link.replace(None);
        let cur_ws = self.active_workspace_id.get_untracked();
        if !target_ws_id.is_nil() && cur_ws != target_ws_id {
            let ws_exists = self
                .workspaces
                .with_untracked(|ws| ws.iter().any(|w| w.id == target_ws_id));
            if !ws_exists {
                return false;
            }
            self.switch_workspace(target_ws_id);
            if self
                .channels
                .with_untracked(|chs| chs.iter().any(|c| c.id == channel_id))
            {
                self.pending_notification_jump.replace(None);
                self.navigate_to_notification_target(channel_id, parent_id, message_id);
            } else {
                self.pending_notification_jump.replace(Some((
                    target_ws_id,
                    channel_id,
                    parent_id,
                    message_id,
                )));
            }
            return true;
        }
        if !self
            .channels
            .with_untracked(|chs| chs.iter().any(|c| c.id == channel_id))
        {
            return false;
        }
        self.navigate_to_notification_target(channel_id, parent_id, message_id);
        true
    }
    pub fn reply_target_for(self, channel_id: Uuid) -> Option<MessageQuoteItem> {
        (!channel_id.is_nil()).then(|| self.reply_targets.with(|m| m.get(&channel_id).cloned())).flatten()
    }
    pub fn active_reply_target(self) -> Option<MessageQuoteItem> {
        let ch = self.active_channel_id.get();
        self.reply_target_for(ch)
    }
    pub fn set_reply_target(self, message: &ChatMessageItem) -> bool {
        if message.pending_outbox || message.parent_id.is_some() || message.channel_id.is_nil() {
            return false;
        }
        let quote = MessageQuoteItem::from_message(message);
        batch(|| {
            self.reply_targets.update(|m| {
                m.insert(message.channel_id, quote);
            });
            if self.editing_message_id.get_untracked().is_some() {
                self.cancel_editing_in_composer();
            }
            self.cancel_inline_edit();
        });
        let _ = self.dispatch_composer_editor_action(ComposerEditorAction::Focus);
        true
    }
    pub fn clear_reply_target(self, channel_id: Option<Uuid>) {
        let target = channel_id.unwrap_or_else(|| self.active_channel_id.get_untracked());
        if !target.is_nil() && self.reply_targets.with_untracked(|m| m.contains_key(&target)) {
            self.reply_targets.update(|m| {
                m.remove(&target);
            });
        }
    }
}

compact_items! {
    pub(crate) fn update_vec_item<T: Clone + 'static>(sig: Signal<Vec<T>>, mut pred: impl FnMut(&T) -> bool, mut edit: impl FnMut(&mut T)) -> bool {
        let found = sig.with_untracked(|l| l.iter().any(&mut pred));
        if found { sig.update(|l| { if let Some(item) = l.iter_mut().find(|x| pred(x)) { edit(item); } }); }
        found
    }
    pub(crate) fn retain_vec_if<T: Clone + 'static>(sig: Signal<Vec<T>>, mut keep: impl FnMut(&T) -> bool) {
        if sig.with_untracked(|l| l.iter().any(|x| !keep(x))) { sig.update(|l| l.retain(&mut keep)); }
    }
    pub(crate) fn spawn_delayed(ms: u64, f: impl FnOnce() + 'static) {
        live_api::spawn_app(async move { timer(Duration::from_millis(ms)).await; f(); });
    }
    #[inline]
    fn msg_sort_key(m: &ChatMessageItem) -> (Uuid, i64, DateTime<Utc>) {
        (m.channel_id, if m.pending_outbox { i64::MAX } else { m.seq }, m.created_at)
    }
    fn insert_message_sorted(all: &mut Vec<ChatMessageItem>, msg: ChatMessageItem) {
        let new_key = msg_sort_key(&msg);
        if all.last().is_none_or(|l| msg_sort_key(l) <= new_key) {
            all.push(msg);
        } else {
            let pos = all.partition_point(|m| msg_sort_key(m) <= new_key);
            all.insert(pos, msg);
        }
    }
    fn next_local_channel_seq(all: &[ChatMessageItem], ch_id: Uuid) -> i64 {
        all.iter()
            .filter(|m| m.channel_id == ch_id && !m.pending_outbox)
            .map(|m| m.seq)
            .max()
            .unwrap_or(0)
            .saturating_add(1)
    }
    #[inline]
    pub(crate) fn parse_avatar_file_id(raw: Option<&str>) -> Option<Uuid> {
        raw.and_then(|s| s.strip_prefix("file:")).and_then(|id| Uuid::parse_str(id.trim()).ok())
    }
    pub const MAX_WORKSPACE_NAME_LEN: usize = 60;
    pub fn has_invalid_workspace_name_control_chars(raw: &str) -> bool {
        raw.chars().any(|c| c.is_control() && !c.is_whitespace())
    }
    pub fn normalize_workspace_name_input(raw: &str) -> String {
        raw.split_whitespace().collect::<Vec<_>>().join(" ")
    }
    pub fn workspace_monogram(name: &str) -> String {
        match name.trim().chars().next() {
            Some(c) if c.is_ascii_alphabetic() => c.to_ascii_uppercase().to_string(),
            Some(c) => c.to_string(),
            None => "O".to_string(),
        }
    }
    pub fn demo_workspace_billing(workspace_id: Uuid) -> oarchat_protocol::billing::WorkspaceBillingDto {
        use oarchat_protocol::billing::{
            BillingOfferDto, BillingSubscriptionDto, BillingUsageDto, WorkspaceBillingDto,
            entitlements_for_plan,
        };
        const GB: i64 = 1024 * 1024 * 1024;
        const MB: i64 = 1024 * 1024;
        let now = Utc::now();
        WorkspaceBillingDto {
            workspace_id,
            plan_tier: "team".into(),
            raw_plan_tier: "team".into(),
            founding_lock: false,
            founding_lock_cap: 100,
            founding_lock_claimed: 62,
            founding_lock_remaining: 38,
            billing_enabled: true,
            self_hosted_unrestricted: false,
            provider: "waffo".into(),
            environment: "prod".into(),
            can_manage_billing: true,
            free_storage_gb: 5,
            free_max_file_mb: 20,
            lifecycle_status: "active".into(),
            trial_ends_at: None,
            grace_ends_at: None,
            frozen_at: None,
            cleanup_warned_at: None,
            storage_cleaned_at: None,
            trial_invite_daily_limit: 20,
            usage: BillingUsageDto {
                active_members: 3,
                seat_limit: None,
                storage_used_bytes: 142 * MB,
                base_storage_quota_bytes: 100 * GB,
                extra_storage_packs: 0,
                extra_storage_pack_gb: 100,
                storage_quota_bytes: 100 * GB,
                max_upload_bytes: 250 * MB,
                active_webhooks: 2,
                webhook_limit: 50,
            },
            entitlements: entitlements_for_plan("team", None),
            subscription: Some(BillingSubscriptionDto {
                id: Uuid::from_u128(0x0000_0000_0000_0000_0000_0000_0000_b101),
                kind: "plan".into(),
                plan_tier: "team".into(),
                billing_period: "monthly".into(),
                status: "active".into(),
                waffo_order_id: "demo-sub-1".into(),
                product_name: Some("Cloud Team".into()),
                currency: "USD".into(),
                amount_display: Some("29.00".into()),
                founding_lock: false,
                storage_packs: 0,
                current_period_start: Some(now - chrono::Duration::days(5)),
                current_period_end: Some(now + chrono::Duration::days(25)),
                canceled_at: None,
                pending_plan_tier: None,
                pending_plan_effective_at: None,
            }),
            addons: Vec::new(),
            licenses: Vec::new(),
            offers: vec![
                BillingOfferDto {
                    code: "team_founding".into(),
                    kind: "plan".into(),
                    plan_tier: "team".into(),
                    billing_period: "monthly".into(),
                    currency: "USD".into(),
                    price_display: "19.00".into(),
                    monthly_equivalent_display: None,
                    founding_lock: true,
                    available: true,
                    storage_gb: Some(100),
                    max_file_mb: Some(250),
                    storage_packs: None,
                },
                BillingOfferDto {
                    code: "team_founding_yearly".into(),
                    kind: "plan".into(),
                    plan_tier: "team".into(),
                    billing_period: "yearly".into(),
                    currency: "USD".into(),
                    price_display: "199.00".into(),
                    monthly_equivalent_display: Some("16.58".into()),
                    founding_lock: true,
                    available: true,
                    storage_gb: Some(100),
                    max_file_mb: Some(250),
                    storage_packs: None,
                },
                BillingOfferDto {
                    code: "team_monthly".into(),
                    kind: "plan".into(),
                    plan_tier: "team".into(),
                    billing_period: "monthly".into(),
                    currency: "USD".into(),
                    price_display: "29.00".into(),
                    monthly_equivalent_display: None,
                    founding_lock: false,
                    available: true,
                    storage_gb: Some(100),
                    max_file_mb: Some(250),
                    storage_packs: None,
                },
                BillingOfferDto {
                    code: "team_yearly".into(),
                    kind: "plan".into(),
                    plan_tier: "team".into(),
                    billing_period: "yearly".into(),
                    currency: "USD".into(),
                    price_display: "288.00".into(),
                    monthly_equivalent_display: Some("24.00".into()),
                    founding_lock: false,
                    available: true,
                    storage_gb: Some(100),
                    max_file_mb: Some(250),
                    storage_packs: None,
                },
                BillingOfferDto {
                    code: "business_monthly".into(),
                    kind: "plan".into(),
                    plan_tier: "business".into(),
                    billing_period: "monthly".into(),
                    currency: "USD".into(),
                    price_display: "99.00".into(),
                    monthly_equivalent_display: None,
                    founding_lock: false,
                    available: true,
                    storage_gb: Some(500),
                    max_file_mb: Some(500),
                    storage_packs: None,
                },
                BillingOfferDto {
                    code: "business_yearly".into(),
                    kind: "plan".into(),
                    plan_tier: "business".into(),
                    billing_period: "yearly".into(),
                    currency: "USD".into(),
                    price_display: "948.00".into(),
                    monthly_equivalent_display: Some("79.00".into()),
                    founding_lock: false,
                    available: true,
                    storage_gb: Some(500),
                    max_file_mb: Some(500),
                    storage_packs: None,
                },
                BillingOfferDto {
                    code: "storage_100gb_monthly".into(),
                    kind: "storage_addon".into(),
                    plan_tier: "team".into(),
                    billing_period: "monthly".into(),
                    currency: "USD".into(),
                    price_display: "5.00".into(),
                    monthly_equivalent_display: Some("5.00".into()),
                    founding_lock: false,
                    available: true,
                    storage_gb: Some(100),
                    max_file_mb: None,
                    storage_packs: Some(1),
                },
                BillingOfferDto {
                    code: "storage_100gb_yearly".into(),
                    kind: "storage_addon".into(),
                    plan_tier: "team".into(),
                    billing_period: "yearly".into(),
                    currency: "USD".into(),
                    price_display: "50.00".into(),
                    monthly_equivalent_display: Some("4.17".into()),
                    founding_lock: false,
                    available: true,
                    storage_gb: Some(100),
                    max_file_mb: None,
                    storage_packs: Some(1),
                },
                BillingOfferDto {
                    code: "storage_500gb_monthly".into(),
                    kind: "storage_addon".into(),
                    plan_tier: "team".into(),
                    billing_period: "monthly".into(),
                    currency: "USD".into(),
                    price_display: "20.00".into(),
                    monthly_equivalent_display: Some("20.00".into()),
                    founding_lock: false,
                    available: true,
                    storage_gb: Some(500),
                    max_file_mb: None,
                    storage_packs: Some(5),
                },
            ],
        }
    }
    fn resolve_category_id_in_slices(chs: &[ChannelItem], cats: &[ChannelCategoryItem], channel_id: Uuid) -> Option<Uuid> {
        if chs.iter().find(|c| c.id == channel_id)?.kind == "dm" {
            return Some(cats.iter().find(|c| c.kind == "direct").map_or(LOCAL_DEFAULT_DIRECT_CATEGORY_ID, |c| c.id));
        }
        cats.iter().find(|c| c.kind != "direct" && c.channel_ids.contains(&channel_id)).map(|c| c.id)
            .or_else(|| Some(cats.iter().find(|c| c.kind == "channels").map_or(LOCAL_DEFAULT_CHANNELS_CATEGORY_ID, |c| c.id)))
    }

    impl ClientStore {
        pub(crate) fn build_base(scenario: Option<&str>, live_mode: bool) -> Self {
            #[cfg(test)]
            oarchat_nshm::enable_in_memory_credential_test_mode();
            let (initial_locale_pref, initial_locale) = if matches!(scenario, Some("chat_en" | "auth_en")) {
                (LocalePreference::En, Locale::En)
            } else if scenario.is_some() {
                (LocalePreference::ZhCn, Locale::ZhCn)
            } else {
                let pref = detect_initial_locale_preference();
                (pref, resolve_locale_preference(pref))
            };
            let (mut initial_viewport, initial_height, initial_fold) = match scenario {
                Some("mobile_hub_light" | "mobile_chat_dark") => (
                    ViewportProfile { width: 390.0, is_touch: true, text_scale: 1.0, reduce_motion: false, chrome: Default::default() },
                    844.0_f32,
                    oarchat_ui::FoldGeometry::default(),
                ),
                Some("compact_320_scale_130") => (
                    ViewportProfile { width: 320.0, is_touch: true, text_scale: 1.3, reduce_motion: true, chrome: Default::default() },
                    568.0_f32,
                    oarchat_ui::FoldGeometry::default(),
                ),
                Some("pad_landscape_light" | "pad_landscape_dark") => (
                    ViewportProfile { width: 1194.0, is_touch: true, text_scale: 1.0, reduce_motion: false, chrome: Default::default() },
                    834.0_f32,
                    oarchat_ui::FoldGeometry::default(),
                ),
                Some("pad_portrait_light") => (
                    ViewportProfile { width: 834.0, is_touch: true, text_scale: 1.0, reduce_motion: false, chrome: Default::default() },
                    1194.0_f32,
                    oarchat_ui::FoldGeometry::default(),
                ),
                Some("pad_split50_light") => (
                    ViewportProfile { width: 700.0, is_touch: true, text_scale: 1.0, reduce_motion: false, chrome: Default::default() },
                    834.0_f32,
                    oarchat_ui::FoldGeometry::default(),
                ),
                Some("duo_outer_light") => (
                    ViewportProfile {
                        width: 466.0,
                        is_touch: true,
                        text_scale: 1.0,
                        reduce_motion: false,
                        chrome: oarchat_ui::WindowChromeInsets { safe_right: 72.0, ..Default::default() },
                    },
                    678.0_f32,
                    oarchat_ui::FoldGeometry::default(),
                ),
                Some("duo_land_light") => (
                    ViewportProfile { width: 951.0, is_touch: true, text_scale: 1.0, reduce_motion: false, chrome: Default::default() },
                    669.0_f32,
                    oarchat_ui::FoldGeometry::default(),
                ),
                Some("duo_port_light") => (
                    ViewportProfile { width: 669.0, is_touch: true, text_scale: 1.0, reduce_motion: false, chrome: Default::default() },
                    951.0_f32,
                    oarchat_ui::FoldGeometry::default(),
                ),
                Some("fold_flat_light") => (
                    ViewportProfile { width: 736.0, is_touch: true, text_scale: 1.0, reduce_motion: false, chrome: Default::default() },
                    820.0_f32,
                    oarchat_ui::FoldGeometry::default(),
                ),
                Some("fold_book_light") => (
                    ViewportProfile { width: 820.0, is_touch: true, text_scale: 1.0, reduce_motion: false, chrome: Default::default() },
                    680.0_f32,
                    oarchat_ui::FoldGeometry {
                        posture: oarchat_ui::FoldPosture::BookVertical { hinge_left: 396.0, hinge_right: 424.0 },
                        top_right_occlusion_inset: 0.0,
                        top_left_occlusion_inset: 0.0,
                    },
                ),
                Some("fold_tabletop_light") => (
                    ViewportProfile { width: 820.0, is_touch: true, text_scale: 1.0, reduce_motion: false, chrome: Default::default() },
                    680.0_f32,
                    oarchat_ui::FoldGeometry {
                        posture: oarchat_ui::FoldPosture::TabletopHorizontal { hinge_top: 326.0, hinge_bottom: 354.0 },
                        top_right_occlusion_inset: 0.0,
                        top_left_occlusion_inset: 0.0,
                    },
                ),
                Some("fold_cover_light") => (
                    ViewportProfile { width: 344.0, is_touch: true, text_scale: 1.0, reduce_motion: false, chrome: Default::default() },
                    832.0_f32,
                    oarchat_ui::FoldGeometry::default(),
                ),
                _ => (ViewportProfile::default(), 0.0_f32, oarchat_ui::FoldGeometry::default()),
            };
            let initial_theme = match scenario {
                Some("chat_dark" | "mobile_chat_dark" | "pad_landscape_dark") => ThemePreference::Dark,
                Some(
                    "chat_light" | "auth_light" | "settings_light" | "mobile_hub_light"
                    | "pad_landscape_light" | "pad_portrait_light" | "pad_split50_light"
                    | "duo_outer_light" | "duo_land_light" | "duo_port_light"
                    | "fold_flat_light" | "fold_book_light" | "fold_tabletop_light"
                    | "fold_cover_light",
                ) => ThemePreference::Light,
                _ if live_mode => {
                    let pref = detect_initial_theme();
                    if pref != ThemePreference::System {
                        set_color_scheme(match pref {
                            ThemePreference::System => Appearance::System,
                            ThemePreference::Light => Appearance::Light,
                            ThemePreference::Dark => Appearance::Dark,
                        });
                    }
                    pref
                }
                _ => ThemePreference::System,
            };
            let initial_density = if live_mode { detect_initial_density() } else { MessageDensity::Cozy };
            if live_mode {
                let sc = detect_initial_text_scale();
                if (sc - 1.0).abs() >= 0.01 {
                    initial_viewport.text_scale = sc;
                    set_font_scale(Some(sc));
                }
            }
            // Never expose previous account's `BootSnapshot` workspaces/channels/previews
            // on cold start before identity is confirmed: unverified live startup stays
            // on user-data-free `AuthStage::Restoring` (while preserving non-sensitive
            // device UI preferences like theme, density, text scale, and locale).
            let initial_auth = if matches!(scenario, Some("auth_light" | "auth_en")) {
                AuthStage::SignIn
            } else if live_mode {
                if is_boot_signed_out() { AuthStage::SignIn } else { AuthStage::Restoring }
            } else {
                AuthStage::Authenticated
            };
            let base_url = live_api::default_api_base_url();
            let seed = if live_mode { FixtureSeed::default() } else { FixtureSeed::demo(initial_locale) };
            let boot_user_name = scenario.map_or_else(String::new, |_| "苏眠".to_string());
            let mut initial_md_cache = ByteBoundedLru::new(MAX_PARSED_MARKDOWN_CACHE, usize::MAX);
            if scenario.is_some() {
                for m in &seed.messages {
                    initial_md_cache.insert(
                        Self::markdown_cache_key(m.id, &m.body),
                        CachedMarkdownEntry {
                            content: Arc::new(oarchat_markdown::parse_message(&m.body)),
                            preview_urls: Arc::new(crate::link_preview::extract_preview_urls(
                                &m.body,
                                crate::link_preview::MAX_MESSAGE_LINK_PREVIEWS,
                            )),
                        },
                        1,
                    );
                }
            }
            let (viewport_sig, viewport_height_sig, fold_geometry_sig, focus_mode_sig) = (
                signal(initial_viewport),
                signal(initial_height),
                signal(initial_fold),
                signal(FocusModeState::default()),
            );
            let (thread_unread_counts_sig, external_channel_unread_counts_sig, overlay_sig) = (
                signal(HashMap::new()),
                signal(HashMap::<Uuid, ExternalChannelUnread>::new()),
                signal(None),
            );
            let mentions_list_sig = signal(seed.mentions_list.clone());
            let mentions_meta_sig: Signal<HashMap<Uuid, MentionMeta>> = signal(HashMap::new());
            let threads_list_sig = signal(seed.threads_list.clone());
            let threads_meta_sig: Signal<HashMap<Uuid, ThreadSummaryMeta>> = signal(HashMap::new());
            let followed_thread_ids_sig: Signal<HashSet<Uuid>> = signal(HashSet::new());
            let active_channel_id_sig = signal(seed.ch_design);
            let online_user_ids_sig = signal(seed.members.iter().filter(|m| m.online).map(|m| m.id).collect());
            let (channels_sig, messages_sig, members_sig) = (signal(seed.channels.clone()), signal(seed.messages.clone()), signal(seed.members.clone()));
            let current_user_name_sig = signal(boot_user_name);
            let meeting_cards_sig = signal(HashMap::new());
            let notebook_cards_sig = signal(HashMap::new());
            let structured_cards_sig = signal(HashMap::new());
            let email_metas_sig = signal(HashMap::new());
            let analytics_cards_sig = signal(HashMap::new());
            let analytics = crate::analytics_state::AnalyticsClientState::new();
            let monitor_cards_sig = signal(HashMap::new());
            let monitor = crate::monitor_state::MonitorClientState::new();
            let issue_cards_sig = signal(HashMap::new());
            let issues = crate::issues_state::IssuesClientState::new();
            let demo_owner_id = seed.members.first().map(|m| m.id).unwrap_or_else(Uuid::nil);
            let notebook = crate::notebook_state::NotebookClientState::new(
                live_mode,
                seed.ws_id,
                Some(seed.ch_design),
                demo_owner_id,
            );

            let prev_active_msgs: Stored<(Uuid, Arc<Vec<ChatMessageItem>>)> =
                stored((Uuid::nil(), Arc::new(Vec::new())));
            let active_channel_messages_memo = computed(move || {
                let cid = active_channel_id_sig.get();
                messages_sig.with(|all| {
                    if let Some(hit) = prev_active_msgs.with(|(prev_cid, prev_arc)| {
                        if *prev_cid == cid
                            && all
                                .iter()
                                .filter(|m| m.channel_id == cid && m.parent_id.is_none())
                                .eq(prev_arc.iter())
                        {
                            Some(Arc::clone(prev_arc))
                        } else {
                            None
                        }
                    }) {
                        return hit;
                    }
                    let next = Arc::new(
                        all.iter()
                            .filter(|m| m.channel_id == cid && m.parent_id.is_none())
                            .cloned()
                            .collect::<Vec<_>>(),
                    );
                    prev_active_msgs.replace((cid, Arc::clone(&next)));
                    next
                })
            });
            let member_index_memo = computed(move || members_sig.with(|l| Arc::new(MemberIndex::from_members(l))));
            let mention_names_memo = computed(move || {
                let cur = current_user_name_sig.get();
                members_sig.with(|l| Arc::new(MentionNameIndex::build(l, &cur)))
            });
            let active_channel_meta_memo = computed(move || {
                let cid = active_channel_id_sig.get();
                channels_sig.with(|list| list.iter().find(|c| c.id == cid).map(|c| ActiveChannelMeta {
                    id: c.id, name: c.name.clone(), topic: c.topic.clone(), kind: c.kind.clone(),
                    is_default: c.is_default, can_manage: c.can_manage, pinned_count: c.pinned_count, notify_level: c.notify_level.clone(),
                }))
            });
            let channel_unread_map_memo = computed(move || {
                channels_sig.with(|chs| Arc::new(chs.iter().filter(|c| c.unread_count > 0 || c.mention_count > 0).map(|c| (c.id, (c.unread_count, c.mention_count))).collect::<HashMap<_, _>>()))
            });
            let unread_summary_memo = computed(move || {
                if focus_mode_sig.with(|f| f.active) { return UnreadSummary::default(); }
                // 1. Collect per-channel muted/read metadata for thread & mention filtering.
                let (ch_muted_map, ch_read_floor_map): (HashMap<Uuid, bool>, HashMap<Uuid, i64>) =
                    channels_sig.with(|chs| {
                        let mut muted = HashMap::with_capacity(chs.len());
                        let mut floors = HashMap::with_capacity(chs.len());
                        for c in chs {
                            muted.insert(
                                c.id,
                                matches!(c.notify_level.as_str(), "none" | "mute" | "muted"),
                            );
                            floors.insert(c.id, c.last_read_seq.max(c.cleared_before_seq));
                        }
                        (muted, floors)
                    });
                let mut root_channel_map: HashMap<Uuid, Uuid> = threads_list_sig.with(|tl| {
                    tl.iter().map(|m| (m.id, m.channel_id)).collect()
                });
                mentions_list_sig.with(|mlist| {
                    for m in mlist {
                        if let Some(pid) = m.parent_id {
                            root_channel_map.entry(pid).or_insert(m.channel_id);
                        }
                    }
                });
                // 2. Partition thread unreads:
                //    - Threads inside muted channels are excluded from all badges (parity with backend push.rs).
                //    - Threads explicitly known as unfollowed (`following == false`) are excluded from
                //      `desktop_badge_count` (matching backend `EXISTS thread_follows`), while still
                //      appearing in the Threads view list.
                let mut unread_threads = 0u32;
                let mut actionable_thread_unread_by_ch: HashMap<Uuid, u32> = HashMap::new();
                let mut actionable_thread_roots: HashSet<Uuid> = HashSet::new();
                let mut orphan_actionable_thread_unread = 0u32;
                thread_unread_counts_sig.with(|counts| {
                    if counts.is_empty() {
                        return;
                    }
                    followed_thread_ids_sig.with(|followed| {
                        threads_meta_sig.with(|tmeta| {
                            for (&rid, &cnt) in counts {
                                if cnt == 0 {
                                    continue;
                                }
                                let cid_opt = root_channel_map.get(&rid).copied();
                                if cid_opt.is_some_and(|cid| {
                                    ch_muted_map.get(&cid).copied().unwrap_or(false)
                                }) {
                                    continue;
                                }
                                unread_threads = unread_threads.saturating_add(cnt);
                                let is_followed = followed.contains(&rid)
                                    || tmeta.get(&rid).map_or(
                                        // Unknown/orphan thread key before `threads_meta` loads:
                                        // include only when not explicitly marked unfollowed.
                                        cid_opt.is_none(),
                                        |m| m.following,
                                    );
                                if is_followed {
                                    actionable_thread_roots.insert(rid);
                                    if let Some(cid) = cid_opt {
                                        let e = actionable_thread_unread_by_ch
                                            .entry(cid)
                                            .or_insert(0);
                                        *e = e.saturating_add(cnt);
                                    } else {
                                        orphan_actionable_thread_unread =
                                            orphan_actionable_thread_unread.saturating_add(cnt);
                                    }
                                }
                            }
                        });
                    });
                });
                // 3. Measure overlap between unread thread-reply @mentions and actionable tracked
                //    threads so `mentions`-only channels never double-count a thread @mention.
                let mut overlap_thread_mentions_by_ch: HashMap<Uuid, u32> = HashMap::new();
                if !actionable_thread_roots.is_empty() {
                    mentions_list_sig.with(|mlist| {
                        mentions_meta_sig.with(|mmeta| {
                            for m in mlist {
                                let Some(pid) = m.parent_id else { continue; };
                                if !actionable_thread_roots.contains(&pid) {
                                    continue;
                                }
                                let is_unread = mmeta.get(&m.id).map_or_else(
                                    || {
                                        let floor = ch_read_floor_map
                                            .get(&m.channel_id)
                                            .copied()
                                            .unwrap_or(0);
                                        m.seq > floor
                                    },
                                    |e| e.unread,
                                );
                                if is_unread {
                                    let e = overlap_thread_mentions_by_ch
                                        .entry(m.channel_id)
                                        .or_insert(0);
                                    *e = e.saturating_add(1);
                                }
                            }
                        });
                    });
                }
                let (
                    total_unread,
                    channel_unread,
                    dm_unread,
                    unread_mentions,
                    mobile_messages_unread,
                    badge_channels,
                ) = channels_sig.with(|chs| {
                    chs.iter().fold(
                        (0u32, 0u32, 0u32, 0u32, 0u32, 0u32),
                        |(t, ch, dm, m, mob, b), c| {
                            let is_muted =
                                matches!(c.notify_level.as_str(), "none" | "mute" | "muted");
                            if is_muted {
                                return (t, ch, dm, m, mob, b);
                            }
                            let is_dm = c.is_direct();
                            let dm_eff = c.unread_count.max(c.mention_count);
                            let (ch, dm, t_add) = if is_dm {
                                (ch, dm.saturating_add(dm_eff), dm_eff)
                            } else {
                                (
                                    ch.saturating_add(c.unread_count),
                                    dm,
                                    c.unread_count,
                                )
                            };
                            // Avoid double-counting @mentions inside DMs on the mobile
                            // Messages tab badge: a DM @mention is already counted in
                            // `dm.unread_count` unless it is a thread-only DM mention.
                            let mob_add = if is_dm { dm_eff } else { c.mention_count };
                            let t_u = actionable_thread_unread_by_ch
                                .get(&c.id)
                                .copied()
                                .unwrap_or(0);
                            // Deduplicate thread-reply @mentions between `c.mention_count` and
                            // `thread_unread_counts` so a single thread @mention counts as 1
                            // (matching backend `push.rs` `COUNT(DISTINCT message_id)`).
                            let badge_add = if !is_dm && c.notify_level == "mentions" {
                                let overlap = overlap_thread_mentions_by_ch
                                    .get(&c.id)
                                    .copied()
                                    .unwrap_or(0)
                                    .min(t_u)
                                    .min(c.mention_count);
                                c.mention_count
                                    .saturating_sub(overlap)
                                    .saturating_add(t_u)
                            } else {
                                c.unread_count
                                    .saturating_add(t_u)
                                    .max(c.mention_count)
                            };
                            (
                                t.saturating_add(t_add),
                                ch,
                                dm,
                                m.saturating_add(c.mention_count),
                                mob.saturating_add(mob_add),
                                b.saturating_add(badge_add),
                            )
                        },
                    )
                });
                let external_unread: u32 = external_channel_unread_counts_sig.with(|ext| {
                    ext.iter()
                        .filter(|(cid, entry)| entry.count > 0 && !ch_muted_map.contains_key(*cid))
                        .map(|(_, entry)| entry.count)
                        .fold(0u32, u32::saturating_add)
                });
                let desktop_badge_count = badge_channels
                    .saturating_add(orphan_actionable_thread_unread)
                    .saturating_add(external_unread);
                UnreadSummary {
                    total_unread,
                    channel_unread,
                    dm_unread,
                    unread_mentions,
                    unread_threads,
                    mobile_messages_unread,
                    desktop_badge_count,
                }
            });
            let viewport_flags_memo = computed(move || {
                let h = viewport_height_sig.get();
                let fg = fold_geometry_sig.get();
                viewport_sig.with(|p| ViewportFlags::from_profile_and_fold(p, h, fg))
            });
            let viewport_chrome_memo = computed(move || viewport_sig.with(|p| p.chrome));
            let reduce_motion_memo = computed(move || viewport_sig.with(|p| p.reduce_motion));
            let has_any_meeting_cards_memo = computed(move || meeting_cards_sig.with(|m| !m.is_empty()));
            let has_any_notebook_cards_memo = computed(move || notebook_cards_sig.with(|m| !m.is_empty()));
            let has_any_structured_cards_memo = computed(move || structured_cards_sig.with(|m| !m.is_empty()));
            let has_any_email_metas_memo = computed(move || email_metas_sig.with(|m| !m.is_empty()));
            let has_any_analytics_cards_memo = computed(move || analytics_cards_sig.with(|m| !m.is_empty()));
            let has_any_monitor_cards_memo = computed(move || monitor_cards_sig.with(|m| !m.is_empty()));
            let has_any_issue_cards_memo = computed(move || issue_cards_sig.with(|m| !m.is_empty()));

            let store = Self::from_init(StoreInit {
                live_mode, base_url, initial_locale_pref, initial_locale, initial_theme, initial_density, initial_auth,
                initial_settings_open: matches!(scenario, Some("settings_light")),
                initial_mobile_chat: matches!(scenario, Some("mobile_chat_dark")),
                seed, viewport_sig, viewport_height_sig, fold_geometry_sig, focus_mode_sig, thread_unread_counts_sig, external_channel_unread_counts_sig, overlay_sig,
                mentions_list_sig, mentions_meta_sig, threads_list_sig, threads_meta_sig, followed_thread_ids_sig,
                channels_sig,
                active_channel_id_sig, messages_sig, online_user_ids_sig, members_sig, current_user_name_sig, meeting_cards_sig,
                notebook_cards_sig, structured_cards_sig, email_metas_sig, notebook, analytics_cards_sig, analytics,
                monitor_cards_sig, monitor, issue_cards_sig, issues,
                initial_md_cache, active_channel_messages_memo, member_index_memo, mention_names_memo,
                active_channel_meta_memo, channel_unread_map_memo, unread_summary_memo, viewport_flags_memo,
                viewport_chrome_memo, reduce_motion_memo, has_any_meeting_cards_memo, has_any_notebook_cards_memo,
                has_any_structured_cards_memo, has_any_email_metas_memo, has_any_analytics_cards_memo,
                has_any_monitor_cards_memo, has_any_issue_cards_memo,
            });
            store
                .notebook
                .parsed_markdown_cache
                .replace(Some(store.parsed_markdown_cache));
            if !cfg!(test) {
                crate::notebook_api::probe_biometric_availability_async(store);
                if scenario.is_none() {
                    store.hydrate_emoji_memory_for_user(None);
                }
            }
            store
        }
        /// Hydrates a local `BootSnapshot` + `WorkspaceSidebarSnapshot` ONLY after
        /// native credentials have already confirmed `(expected_user_id, expected_base_url)`
        /// match the persisted snapshot. Leaves `session_identity_verified == false` until
        /// `/v1/me` verifies the refreshed access token, preventing unverified-view API writes.
        #[cfg(not(target_arch = "wasm32"))]
        pub(crate) fn apply_verified_local_boot_snapshot(
            self,
            expected_user_id: Uuid,
            expected_base_url: &str,
        ) -> bool {
            let expected_canonical = normalize_api_origin(expected_base_url);
            if expected_user_id.is_nil() || expected_canonical.is_empty() {
                return false;
            }
            let Some(snap) = load_boot_snapshot() else {
                return false;
            };
            if snap.user_id != expected_user_id
                || normalize_api_origin(&snap.api_base_url) != expected_canonical
            {
                return false;
            }
            let collapsed_init = load_persisted_collapsed_categories();
            let workspaces: Vec<WorkspaceItem> = snap
                .workspaces
                .iter()
                .map(|w| WorkspaceItem {
                    id: w.id,
                    name: w.name.clone(),
                    slug: w.slug.clone(),
                    role: if w.role.is_empty() {
                        "member".into()
                    } else {
                        w.role.clone()
                    },
                    plan: "free".into(),
                    member_count: w.member_count,
                })
                .collect();
            let (channels, active_ch_id, boot_categories) = {
                let ws_snap_opt = if cfg!(all(not(test), not(target_arch = "wasm32"))) {
                    load_workspace_sidebar_snapshot_cached(
                        snap.user_id,
                        snap.active_workspace_id,
                        expected_base_url,
                    )
                } else {
                    load_workspace_sidebar_snapshot(
                        snap.user_id,
                        snap.active_workspace_id,
                        expected_base_url,
                    )
                };
                if let Some(ws_snap) = ws_snap_opt {
                    let compact_notify = load_workspace_notify_levels(
                        snap.user_id,
                        snap.active_workspace_id,
                        expected_base_url,
                    );
                    let chs: Vec<ChannelItem> = ws_snap
                        .channels
                        .iter()
                        .map(|dto| {
                            let mut item = live_api::channel_from_dto(dto, Some(snap.user_id));
                            if let Some(lv) = compact_notify
                                .as_ref()
                                .and_then(|m| m.get(&item.id))
                                .or_else(|| ws_snap.notify_levels.get(&item.id))
                            {
                                item.notify_level = lv.clone();
                            }
                            item
                        })
                        .collect();
                    let remembered = snap.active_channel_ids.get(&snap.active_workspace_id).copied();
                    let picked = remembered
                        .filter(|cid| chs.iter().any(|c| c.id == *cid))
                        .or_else(|| {
                            chs.iter()
                                .find(|c| c.is_default)
                                .or_else(|| chs.first())
                                .map(|c| c.id)
                        })
                        .unwrap_or_default();
                    let cats = category_items_from_dtos(ws_snap.categories, &collapsed_init);
                    (chs, picked, cats)
                } else {
                    let remembered = snap
                        .active_channel_ids
                        .get(&snap.active_workspace_id)
                        .copied()
                        .unwrap_or_default();
                    (Vec::new(), remembered, Vec::new())
                }
            };
            batch(|| {
                self.current_user_id.set(Some(snap.user_id));
                self.hydrate_emoji_memory_for_user(Some(snap.user_id));
                self.current_user_name.set(snap.user_name);
                self.current_user_email.set(snap.user_email);
                self.current_user_title.set(snap.user_title);
                self.current_user_avatar_url.set(snap.user_avatar_url);
                self.current_avatar_preset.set(snap.avatar_preset);
                if snap.status_expires_at.is_none_or(|exp| exp > Utc::now())
                    && (!snap.status_emoji.is_empty() || !snap.status_text.is_empty())
                {
                    self.set_current_user_status_parts_local(
                        snap.status_emoji,
                        snap.status_text,
                        snap.status_expires_at,
                    );
                }
                if let Some(ws) = workspaces.iter().find(|w| w.id == snap.active_workspace_id) {
                    self.rename_workspace_input.set(ws.name.clone());
                }
                self.workspaces.set(workspaces);
                self.active_workspace_id.set(snap.active_workspace_id);
                if !boot_categories.is_empty() {
                    if let Some(def_ch) = boot_categories.iter().find(|c| c.kind == "channels") {
                        self.channels_expanded.set(!def_ch.collapsed);
                    }
                    if let Some(def_dm) = boot_categories.iter().find(|c| c.kind == "direct") {
                        self.dms_expanded.set(!def_dm.collapsed);
                    }
                    self.channel_categories.set(boot_categories);
                }
                let boot_ch_ids: HashSet<Uuid> = channels.iter().map(|c| c.id).collect();
                if !boot_ch_ids.is_empty() {
                    self.known_workspace_channels.with(|m| {
                        m.insert(snap.active_workspace_id, boot_ch_ids);
                    });
                }
                self.channels.set(channels);
                self.active_channel_id.set(active_ch_id);
                self.last_active_channels.replace(snap.active_channel_ids);
                self.boot_snapshot_origin.replace(Some(expected_canonical));
                self.boot_restored_optimistically.replace(true);
                self.auth_loading.set(false);
                self.auth_register_sending_code.set(false);
                self.magic_link_busy.set(false);
                self.auth_stage.set(AuthStage::Authenticated);
            });
            self.arm_connection_grace_window(CONNECTION_GRACE_MS);
            true
        }
        pub fn show_toast(self, message: String, tone: OpsToastTone) {
            match tone {
                OpsToastTone::Success => self.trigger_haptic(nsh_core::Haptic::Notification(nsh_core::HapticNotification::Success)),
                OpsToastTone::Error => self.trigger_haptic(nsh_core::Haptic::Notification(nsh_core::HapticNotification::Error)),
                OpsToastTone::Warning | OpsToastTone::Info => {}
            }
            let next_gen = self.toast_generation.get().wrapping_add(1);
            self.toast_generation.set(next_gen);
            self.toast.set(Some((message, tone)));
            let ms = match tone { OpsToastTone::Error => 3600, OpsToastTone::Warning => 3200, OpsToastTone::Success | OpsToastTone::Info => 2200 };
            spawn_delayed(ms, move || { if self.toast_generation.get() == next_gen { self.toast.set(None); } });
        }
        pub fn set_users_online_batch(self, updates: &[(Uuid, bool)]) {
            if updates.is_empty() { return; }
            let mut effective = Vec::new();
            self.online_user_ids.with_untracked(|s| {
                for (uid, on) in updates.iter().copied().collect::<HashMap<Uuid, bool>>() {
                    if s.contains(&uid) != on { effective.push((uid, on)); }
                }
            });
            if effective.is_empty() { return; }
            let watcher_updates: Vec<(Signal<bool>, bool)> = self.online_watchers.with(|map| {
                effective.iter().filter_map(|&(uid, on)| map.get(&uid).map(|(sig, _, _)| (*sig, on))).collect()
            });
            batch(|| {
                self.online_user_ids.update(|s| { for &(uid, on) in &effective { if on { s.insert(uid); } else { s.remove(&uid); } } });
                for (sig, on) in watcher_updates { sig.set(on); }
            });
        }
        pub fn replace_online_users(self, next_online: HashSet<Uuid>) {
            let (mut updates, mut dead) = (Vec::new(), Vec::new());
            self.online_watchers.with(|map| {
                map.retain(|uid, (sig, owner, refs)| if *refs > 0 { updates.push((*sig, next_online.contains(uid))); true } else { dead.push(*owner); false });
            });
            for owner in dead { owner.dispose(); }
            batch(|| {
                self.online_user_ids.set(next_online);
                for (sig, on) in updates { sig.set(on); }
            });
        }
        pub fn mark_escape_consumed(self) {
            self.escape_consumed_in_tick.replace(true);
            crate::live_api::spawn_app(async move {
                self.escape_consumed_in_tick.replace(false);
            });
        }
        pub fn is_escape_consumed_untracked(self) -> bool {
            self.escape_consumed_in_tick.with(|v| *v)
        }
        pub fn cancel_editing_in_composer(self) {
            let stashed = self.stashed_pre_edit_draft.get_untracked();
            batch(|| {
                set_defaults!(
                    self.editing_message_id,
                    self.editing_original_body,
                    self.stashed_pre_edit_draft,
                );
                if let Some((draft, mentions, large_paste)) = stashed {
                    let caret = draft.encode_utf16().count();
                    self.composer_draft.set(draft);
                    self.composer_mentions.set(mentions);
                    self.composer_selection.set((caret, caret));
                    self.composer_large_paste.set(large_paste);
                } else {
                    self.composer_draft.set(String::new());
                    self.composer_mentions.set(Vec::new());
                    self.composer_selection.set((0, 0));
                    self.composer_large_paste.set(None);
                }
            });
        }
        pub fn dismiss_mention_picker(self) {
            batch(|| {
                set_defaults!(
                    self.mention_picker_query,
                    self.mention_picker_online_only,
                    self.mention_picker_for_thread,
                    self.mention_picker_multi_select,
                    self.mention_picker_selected_ids,
                    self.composer_mention_manual_open,
                    self.thread_mention_manual_open,
                );
                if self.overlay.get_untracked() == Some(ActiveOverlay::MentionPicker) {
                    self.close_overlay();
                }
            });
        }
        pub fn request_cancel_active_overlay(self) -> bool {
            let Some(ov) = self.overlay.get_untracked() else {
                return false;
            };
            match ov {
                ActiveOverlay::MentionPicker => {
                    self.dismiss_mention_picker();
                }
                ActiveOverlay::MediaStaging => {
                    let busy = self
                        .media_staging
                        .with_untracked(|opt| opt.as_ref().is_some_and(|st| st.sending));
                    if !busy {
                        crate::media_staging::close_media_staging_preview(self);
                    }
                }
                ActiveOverlay::EmojiPicker => {
                    if self.emoji_picker_for_status.get_untracked() {
                        batch(|| {
                            self.emoji_picker_for_status.set(false);
                            self.emoji_search_query.set(String::new());
                            self.emoji_picker_for_thread.set(false);
                            self.emoji_target_message_id.set(None);
                            self.reaction_picker_anchor.set(ReactionPickerAnchor::None);
                            self.composer_emoji_open.set(false);
                            self.thread_emoji_open.set(false);
                            self.overlay.set(Some(ActiveOverlay::CustomStatusSheet));
                        });
                    } else {
                        batch(|| {
                            self.emoji_search_query.set(String::new());
                            self.emoji_picker_for_thread.set(false);
                            self.emoji_target_message_id.set(None);
                            self.reaction_picker_anchor.set(ReactionPickerAnchor::None);
                            self.composer_emoji_open.set(false);
                            self.thread_emoji_open.set(false);
                            self.close_overlay();
                        });
                    }
                }
                ActiveOverlay::EditProfileName | ActiveOverlay::EditProfileTitle => {
                    if !self.profile_edit_busy.get_untracked() {
                        self.close_overlay();
                    }
                }
                ActiveOverlay::CustomStatusSheet => {
                    if self.emoji_picker_for_status.get_untracked() {
                        batch(|| {
                            self.emoji_picker_for_status.set(false);
                            self.emoji_search_query.set(String::new());
                        });
                    } else if !self.status_editor_busy.get_untracked() {
                        self.close_overlay();
                    }
                }
                ActiveOverlay::AvatarCrop => {
                    if !self.avatar_crop_busy.get_untracked() && !self.avatar_picker_busy.get_untracked() {
                        if self.avatar_crop_preview_uri.with_untracked(Option::is_some) {
                            batch(|| {
                                self.set_avatar_crop_preview_uri(None);
                                self.avatar_crop_bytes.set(None);
                                self.avatar_crop_dims.set(None);
                                self.avatar_crop_error.set(None);
                            });
                        } else {
                            self.close_overlay();
                        }
                    }
                }
                ActiveOverlay::ConfirmRemoveAvatar => {
                    if !self.avatar_crop_busy.get_untracked() && !self.avatar_picker_busy.get_untracked() {
                        self.close_overlay();
                    }
                }
                ActiveOverlay::VerifyEmail => {
                    if !self.email_verify_busy.get_untracked() {
                        self.close_overlay();
                    }
                }
                ActiveOverlay::ChangePassword => {
                    if !self.password_busy.get_untracked() && !self.password_sending_code.get_untracked() {
                        self.close_overlay();
                    }
                }
                ActiveOverlay::ForgotPassword => {
                    if !self.forgot_reset_busy.get_untracked() && !self.forgot_reset_sending.get_untracked() {
                        self.close_overlay();
                    }
                }
                ActiveOverlay::ConfirmClearCache => {
                    if !self.advanced_clearing_cache.get_untracked() {
                        self.close_overlay();
                    }
                }
                ActiveOverlay::UploadQuotaBlocked(_) => {
                    self.close_overlay();
                }
                ActiveOverlay::DesktopUpdateDialog => {
                    if !matches!(
                        self.desktop_update_state.get_untracked(),
                        DesktopUpdateState::Installing(_)
                    ) {
                        self.close_overlay();
                    }
                }
                ActiveOverlay::NotebookSecurity => {
                    if !self.notebook.busy.get_untracked() {
                        if self.notebook.security_confirm_regen_open.get_untracked() {
                            self.notebook.security_confirm_regen_open.set(false);
                        } else if self
                            .notebook
                            .security_confirm_uncopied_close_open
                            .get_untracked()
                        {
                            batch(|| {
                                self.notebook.security_confirm_uncopied_close_open.set(false);
                                self.notebook
                                    .security_pending_lock_after_uncopied
                                    .set(false);
                            });
                        } else if self
                            .notebook
                            .pending_recovery_code
                            .with_untracked(Option::is_some)
                            && !self.notebook.security_recovery_copied.get_untracked()
                        {
                            batch(|| {
                                self.notebook
                                    .security_pending_lock_after_uncopied
                                    .set(false);
                                self.notebook.security_confirm_uncopied_close_open.set(true);
                            });
                        } else {
                            self.notebook.clear_inputs();
                            self.notebook.change_pw_expanded.set(false);
                            self.notebook.pending_recovery_code.set(None);
                            self.notebook.reset_security_dialog_state();
                            self.close_overlay();
                        }
                    }
                }
                ActiveOverlay::NotebookForgotPassword
                | ActiveOverlay::NotebookShare(_)
                | ActiveOverlay::NotebookNewTemplate
                | ActiveOverlay::NotebookMoreSheet(_)
                | ActiveOverlay::NotebookFolderEditor { .. }
                | ActiveOverlay::ConfirmDeleteNotebookFolder(_)
                | ActiveOverlay::NotebookMoveToFolder(_)
                | ActiveOverlay::NotebookFolderActionsSheet(_)
                | ActiveOverlay::NotebookImageLightbox { .. }
                | ActiveOverlay::ConfirmTrashNotebookNote(_)
                | ActiveOverlay::ConfirmDestroyNotebookNote(_)
                | ActiveOverlay::ConfirmDeleteNotebookBlock { .. }
                | ActiveOverlay::ConfirmDeleteNotebookImage { .. }
                | ActiveOverlay::ConfirmResetNotebookVault => {
                    if !self.notebook.busy.get_untracked() {
                        self.notebook.clear_inputs();
                        self.close_overlay();
                    }
                }
                ActiveOverlay::WorkspaceRename => {
                    if !self.rename_workspace_busy.get_untracked() {
                        self.close_overlay();
                    }
                }
                ActiveOverlay::WorkspaceSsoConfig | ActiveOverlay::WorkspaceWhiteLabel => {
                    if !self.sso_busy.get_untracked() {
                        self.close_overlay();
                    }
                }
                ActiveOverlay::BotTokenOnce { .. } | ActiveOverlay::SlashSecretOnce { .. } => {}
                ActiveOverlay::ConfirmRotateEmailInbox { .. } => {
                    self.overlay.set(Some(ActiveOverlay::ChannelWebhooks));
                }
                ActiveOverlay::ScheduleComposer { .. } => {
                    if !self.schedule_draft_busy.get_untracked() {
                        self.close_overlay();
                    }
                }
                ActiveOverlay::CreateBot | ActiveOverlay::EditBot { .. } => {
                    if !self.bot_form_busy.get_untracked()
                        && !self.bot_form_avatar_uploading.get_untracked()
                    {
                        self.bot_emoji_picker_open.set(false);
                        self.close_overlay();
                    }
                }
                ActiveOverlay::CreateSlashCommand | ActiveOverlay::EditSlashCommand { .. } => {
                    if !self.slash_form_busy.get_untracked() {
                        self.close_overlay();
                    }
                }
                ActiveOverlay::ConfirmDeleteScheduled { .. } => {
                    self.overlay.set(Some(ActiveOverlay::ScheduledMessages));
                }
                ActiveOverlay::ScheduledMessages
                | ActiveOverlay::ConfirmRotateBotToken { .. }
                | ActiveOverlay::ConfirmRevokeBot { .. }
                | ActiveOverlay::ConfirmRotateSlashSecret { .. }
                | ActiveOverlay::ConfirmDeleteSlashCommand { .. } => {
                    self.close_overlay();
                }
                ActiveOverlay::WorkspaceScimTokens => {
                    if !self.scim_busy.get_untracked() {
                        self.close_overlay();
                    }
                }
                ActiveOverlay::ConfirmRevokeScimToken { .. } => {
                    if !crate::settings::settings_uses_single_column(self)
                        || self.workspace_subview.with_untracked(Option::is_none)
                    {
                        self.overlay.set(Some(ActiveOverlay::WorkspaceScimTokens));
                    } else {
                        self.close_overlay();
                    }
                }
                ActiveOverlay::ManageSessions => {
                    if !self.sessions_loading.get_untracked()
                        && !self.sessions_revoking_others.get_untracked()
                        && self.sessions_revoking_ids.with_untracked(HashSet::is_empty)
                    {
                        self.close_overlay();
                    }
                }
                ActiveOverlay::ConfirmRevokeSession { .. }
                | ActiveOverlay::ConfirmRevokeOtherSessions => {
                    self.overlay.set(Some(ActiveOverlay::ManageSessions));
                }
                ActiveOverlay::ConfirmRevokeWebhook { .. } => {
                    self.overlay.set(Some(ActiveOverlay::ChannelWebhooks));
                }
                ActiveOverlay::ImageLightbox { .. } => {
                    if self.lightbox_mobile_sheet_open.get_untracked() {
                        self.lightbox_mobile_sheet_open.set(false);
                        return true;
                    }
                    batch(|| {
                        self.lightbox_zoom.set(Default::default());
                        self.lightbox_rotation_deg.set(0);
                        self.close_overlay();
                    });
                }
                ActiveOverlay::VideoPlayer { .. } => {
                    if self.video_mobile_sheet_open.get_untracked() {
                        self.video_mobile_sheet_open.set(false);
                        return true;
                    }
                    self.close_overlay();
                }
                ActiveOverlay::SiemTokenCreated { .. } => {
                    // One-time plaintext SIEM token dialog (H4) is locked against accidental Escape dismiss.
                }
                ActiveOverlay::ConnectIntegration { .. } => {
                    if !self.integration_busy.get_untracked()
                        && self.integration_created_url.with_untracked(Option::is_none)
                    {
                        self.close_overlay();
                    }
                }
                ActiveOverlay::ImportWizard { .. } => {
                    if !self.import_wizard_loading.get_untracked() {
                        self.close_overlay();
                    }
                }
                ActiveOverlay::InviteGuest => {
                    if !self.guest_invite_busy.get_untracked() {
                        self.close_overlay();
                    }
                }
                _ => self.close_overlay(),
            }
            true
        }
        pub fn close_overlay(self) {
            let prev_crop_uri = self.avatar_crop_preview_uri.get_untracked();
            if let Some(ref uri) = prev_crop_uri { revoke_blob_url_if_needed(uri.as_str()); }
            let closing_ov = self.overlay.get_untracked();
            batch(|| {
                self.overlay.set(None);
                match closing_ov {
                    Some(ActiveOverlay::ConnectIntegration { .. }) => {
                        self.integration_secret_input.set(String::new());
                        self.integration_created_url.set(None);
                    }
                    Some(ActiveOverlay::WorkspaceSsoConfig | ActiveOverlay::WorkspaceWhiteLabel) => {
                        self.sso_oidc_client_secret.set(String::new());
                        crate::live_api_ext::reset_sso_form_signals_from_config(self);
                    }
                    Some(ActiveOverlay::WorkspaceScimTokens) => {
                        self.scim_last_created_token.set(None);
                        self.scim_token_name_input.set(String::new());
                    }
                    Some(ActiveOverlay::ImportWizard { .. }) => {
                        self.import_wizard_upload_seq
                            .set(self.import_wizard_upload_seq.get_untracked().wrapping_add(1));
                        self.import_wizard_loading.set(false);
                        self.import_slack_token_input.set(String::new());
                        self.import_passphrase_input.set(String::new());
                    }
                    Some(ActiveOverlay::CreateWorkspaceExport { .. } | ActiveOverlay::ExportChannel { .. }) => {
                        self.new_export_passphrase_input.set(String::new());
                    }
                    Some(ActiveOverlay::JoinWorkspace) => {
                        self.join_invite_code_input.set(String::new());
                    }
                    Some(ActiveOverlay::VerifyEmail) => {
                        self.reopen_change_password_after_verify.set(false);
                        self.verify_code_input.set(String::new());
                        self.email_verify_feedback.set(None);
                    }
                    Some(ActiveOverlay::ChangePassword) => {
                        self.password_current_input.set(String::new());
                        self.password_new_input.set(String::new());
                        self.password_confirm_input.set(String::new());
                        self.password_code_input.set(String::new());
                        self.password_error.set(None);
                        self.password_info.set(None);
                        self.reopen_change_password_after_verify.set(false);
                    }
                    Some(ActiveOverlay::CustomStatusSheet) => {
                        self.status_draft_expiry_key.set(String::new());
                        self.status_editor_error.set(None);
                        self.emoji_picker_for_status.set(false);
                        self.emoji_search_query.set(String::new());
                    }
                    Some(ActiveOverlay::ForgotPassword) => {
                        self.forgot_reset_req_seq.set(
                            self.forgot_reset_req_seq.get_untracked().wrapping_add(1),
                        );
                        self.auth_reset_token.set(String::new());
                        self.password_new_input.set(String::new());
                        self.forgot_reset_confirm_pw.set(String::new());
                        self.forgot_reset_show_pw.set(false);
                        self.forgot_reset_show_confirm.set(false);
                        self.forgot_reset_step.set(1);
                        self.auth_password.set(String::new());
                        self.forgot_reset_feedback.set(None);
                        self.forgot_reset_go_register.set(false);
                        self.forgot_reset_sending.set(false);
                        self.forgot_reset_busy.set(false);
                    }
                    Some(ActiveOverlay::InviteGuest) => {
                        self.guest_invite_email.set(String::new());
                        self.guest_invite_name.set(String::new());
                        self.guest_invite_channel_ids.set(Vec::new());
                    }
                    Some(ActiveOverlay::CreateChannel) => {
                        self.new_channel_name.set(String::new());
                        self.new_channel_topic.set(String::new());
                        self.new_channel_private.set(false);
                        self.new_channel_category_id.set(None);
                        self.new_channel_member_ids.set(Vec::new());
                        self.new_channel_member_query.set(String::new());
                    }
                    Some(ActiveOverlay::RenameCategory { .. }) => {
                        self.rename_category_name_input.set(String::new());
                    }
                    Some(ActiveOverlay::NotebookSecurity) => {
                        self.notebook.clear_inputs();
                        self.notebook.change_pw_expanded.set(false);
                        self.notebook.pending_recovery_code.set(None);
                        self.notebook.reset_security_dialog_state();
                        self.notebook.folder_editor_error.set(None);
                    }
                    Some(
                        ActiveOverlay::NotebookForgotPassword
                        | ActiveOverlay::NotebookShare(_)
                        | ActiveOverlay::NotebookFolderEditor { .. }
                        | ActiveOverlay::NotebookMoveToFolder(_)
                        | ActiveOverlay::ConfirmResetNotebookVault,
                    ) => {
                        self.notebook.clear_inputs();
                        self.notebook.folder_editor_error.set(None);
                    }
                    _ => {}
                }
                if self.avatar_crop_bytes.with_untracked(Option::is_some) { self.avatar_crop_bytes.set(None); }
                if self.avatar_crop_dims.with_untracked(Option::is_some) { self.avatar_crop_dims.set(None); }
                if prev_crop_uri.is_some() { self.avatar_crop_preview_uri.set(None); }
                if self.web_share_ready_bytes.with_untracked(Option::is_some) { self.web_share_ready_bytes.set(None); }
                let _ = self.begin_file_preview_request();
                if self.lightbox_mobile_sheet_open.get_untracked() { self.lightbox_mobile_sheet_open.set(false); }
                if self.video_mobile_sheet_open.get_untracked() { self.video_mobile_sheet_open.set(false); }
            });
        }
        /// Advances `file_preview_request_seq` and resets shared text preview state atomically
        /// so late responses from previously opened files can never overwrite the current file.
        pub(crate) fn begin_file_preview_request(self) -> u64 {
            let next = self
                .file_preview_request_seq
                .get_untracked()
                .wrapping_add(1);
            batch(|| {
                self.file_preview_request_seq.set(next);
                if self.file_preview_content.with_untracked(Option::is_some) {
                    self.file_preview_content.set(None);
                }
                if self.file_preview_parsed.with_untracked(Option::is_some) {
                    self.file_preview_parsed.set(None);
                }
                if self.file_preview_error.with_untracked(Option::is_some) {
                    self.file_preview_error.set(None);
                }
                if self.file_preview_loading_id.with_untracked(Option::is_some) {
                    self.file_preview_loading_id.set(None);
                }
                if self.file_preview_truncated.get_untracked() {
                    self.file_preview_truncated.set(false);
                }
            });
            next
        }

        pub fn close_overlay_if(self, pred: impl FnOnce(&ActiveOverlay) -> bool) {
            if self.overlay.with_untracked(|ov| ov.as_ref().is_some_and(pred)) {
                self.close_overlay();
            }
        }
        pub fn is_notebook_overlay(ov: &ActiveOverlay) -> bool {
            matches!(
                ov,
                ActiveOverlay::NotebookSecurity
                    | ActiveOverlay::NotebookForgotPassword
                    | ActiveOverlay::NotebookShare(_)
                    | ActiveOverlay::NotebookNewTemplate
                    | ActiveOverlay::NotebookMoreSheet(_)
                    | ActiveOverlay::NotebookFolderEditor { .. }
                    | ActiveOverlay::ConfirmDeleteNotebookFolder(_)
                    | ActiveOverlay::NotebookMoveToFolder(_)
                    | ActiveOverlay::NotebookFolderActionsSheet(_)
                    | ActiveOverlay::NotebookImageLightbox { .. }
                    | ActiveOverlay::ConfirmTrashNotebookNote(_)
                    | ActiveOverlay::ConfirmDestroyNotebookNote(_)
                    | ActiveOverlay::ConfirmDeleteNotebookBlock { .. }
                    | ActiveOverlay::ConfirmDeleteNotebookImage { .. }
                    | ActiveOverlay::ConfirmResetNotebookVault
            )
        }
        pub fn is_one_time_secret_overlay_open_untracked(self) -> bool {
            self.overlay.with_untracked(|ov| {
                matches!(
                    ov,
                    Some(ActiveOverlay::BotTokenOnce { .. } | ActiveOverlay::SlashSecretOnce { .. })
                )
            })
        }
        pub fn present_one_time_secret_overlay(self, next: ActiveOverlay) {
            if self.is_one_time_secret_overlay_open_untracked() {
                self.pending_secret_overlays.with(|q| q.push_back(next));
            } else {
                self.overlay.set(Some(next));
            }
        }
        pub fn dismiss_one_time_secret_overlay(self) {
            let queued = self.pending_secret_overlays.with(VecDeque::pop_front);
            self.overlay.set(queued);
        }
        pub fn close_notebook_overlays(self) {
            self.close_overlay_if(Self::is_notebook_overlay);
        }
        pub fn insert_link_preview_with_bytes(self, preview: LinkPreviewItem, backing_bytes: usize) {
            let key = preview.url.clone();
            let new_img = preview.image_url.clone();
            let new_av = preview.avatar_url.clone();
            let est = preview.url.len()
                + preview.title.len()
                + preview.description.len()
                + preview.image_url.as_ref().map_or(0, |u| u.len().max(backing_bytes))
                + preview.avatar_url.as_ref().map_or(0, |u| u.len().max(backing_bytes))
                + 256;
            self.link_previews.insert_with_evict(key, Arc::new(preview), est, |old| {
                if let Some(ref img) = old.image_url
                    && new_img.as_deref() != Some(img.as_str())
                {
                    revoke_blob_url_if_needed(img);
                }
                if let Some(ref av) = old.avatar_url
                    && new_av.as_deref() != Some(av.as_str())
                {
                    revoke_blob_url_if_needed(av);
                }
            });
        }
        /// Evicts cached messages for all non-active channels from RAM (preserving pending
        /// outbox messages and the active thread's root channel) so switching back after a
        /// WebSocket disconnect fetches fresh state rather than serving stale gaps.
        pub(crate) fn evict_inactive_channels_from_memory(self, active_channel_id: Uuid) {
            let active_root = self.active_thread_root_id.get_untracked();
            let root_ch = active_root.and_then(|rid| {
                self.messages
                    .with_untracked(|all| all.iter().find(|m| m.id == rid).map(|m| m.channel_id))
            });
            self.recent_channel_lru.with(|lru| {
                lru.retain(|&id| id == active_channel_id || root_ch == Some(id));
            });
            let needs_evict = self.messages.with_untracked(|all| {
                all.iter().any(|m| {
                    !m.pending_outbox
                        && m.channel_id != active_channel_id
                        && root_ch != Some(m.channel_id)
                })
            });
            if needs_evict {
                self.messages.update(|all| {
                    all.retain(|m| {
                        m.pending_outbox
                            || m.channel_id == active_channel_id
                            || root_ch == Some(m.channel_id)
                    });
                });
            }
        }
        fn collect_retained_secondary_msg_keys(self) -> HashSet<Uuid> {
            let mut keep = HashSet::new();
            for sig in [
                self.pinned_items,
                self.saved_items,
                self.later_items,
                self.mentions_list,
                self.threads_list,
                self.search_results,
            ] {
                sig.with_untracked(|list| {
                    for m in list {
                        keep.insert(m.id);
                        keep.insert(m.stable_key());
                        if let Some(ck) = m.client_key {
                            keep.insert(ck);
                        }
                    }
                });
            }
            keep
        }
        pub(crate) fn prune_message_metadata_maps(self, keys: &HashSet<Uuid>) {
            if keys.is_empty() {
                return;
            }
            if self
                .meeting_cards
                .with_untracked(|m| keys.iter().any(|k| m.contains_key(k)))
            {
                self.meeting_cards.update(|m| {
                    for k in keys {
                        m.remove(k);
                    }
                });
            }
            if self
                .notebook_cards
                .with_untracked(|m| keys.iter().any(|k| m.contains_key(k)))
            {
                self.notebook_cards.update(|m| {
                    for k in keys {
                        m.remove(k);
                    }
                });
            }
            if self
                .structured_cards
                .with_untracked(|m| keys.iter().any(|k| m.contains_key(k)))
            {
                self.structured_cards.update(|m| {
                    for k in keys {
                        m.remove(k);
                    }
                });
            }
            if self
                .analytics_cards
                .with_untracked(|m| keys.iter().any(|k| m.contains_key(k)))
            {
                self.analytics_cards.update(|m| {
                    for k in keys {
                        m.remove(k);
                    }
                });
            }
            if self
                .monitor_cards
                .with_untracked(|m| keys.iter().any(|k| m.contains_key(k)))
            {
                self.monitor_cards.update(|m| {
                    for k in keys {
                        m.remove(k);
                    }
                });
            }
            if self
                .issue_cards
                .with_untracked(|m| keys.iter().any(|k| m.contains_key(k)))
            {
                self.issue_cards.update(|m| {
                    for k in keys {
                        m.remove(k);
                    }
                });
            }
            if self
                .email_metas
                .with_untracked(|m| keys.iter().any(|k| m.contains_key(k)))
            {
                self.email_metas.update(|m| {
                    for k in keys {
                        m.remove(k);
                    }
                });
            }
            if self
                .internal_only_msg_ids
                .with_untracked(|s| keys.iter().any(|k| s.contains(k)))
            {
                self.internal_only_msg_ids.update(|s| {
                    for k in keys {
                        s.remove(k);
                    }
                });
            }
            if self
                .message_icon_emojis
                .with_untracked(|m| keys.iter().any(|k| m.contains_key(k)))
            {
                self.message_icon_emojis.update(|m| {
                    for k in keys {
                        m.remove(k);
                    }
                });
            }
        }
        pub fn retain_recent_channels_in_memory(self, active_channel_id: Uuid) {
            if active_channel_id.is_nil() { return; }
            let active_root = self.active_thread_root_id.get_untracked();
            let root_ch = active_root.and_then(|rid| self.messages.with_untracked(|all| all.iter().find(|m| m.id == rid).map(|m| m.channel_id)));
            let keep_set: HashSet<Uuid> = self.recent_channel_lru.with(|lru| {
                lru.retain(|&id| id != active_channel_id);
                lru.push_front(active_channel_id);
                while lru.len() > MAX_CACHED_CHANNELS_IN_RAM { lru.pop_back(); }
                let mut set: HashSet<Uuid> = lru.iter().copied().collect();
                set.extend(root_ch);
                set
            });
            let root_limit = |cid: Uuid| if cid == active_channel_id { MAX_MESSAGES_PER_CHANNEL_IN_RAM * 2 } else { MAX_MESSAGES_PER_CHANNEL_IN_RAM };
            let reply_limit = |cid: Uuid| if cid == active_channel_id { MAX_MESSAGES_PER_CHANNEL_IN_RAM * 2 } else { MAX_MESSAGES_PER_CHANNEL_IN_RAM };
            let active_thread_reply_limit = MAX_MESSAGES_PER_CHANNEL_IN_RAM * 2;
            let needs_evict = self.messages.with_untracked(|all| {
                let mut root_counts: HashMap<Uuid, usize> = HashMap::new();
                let mut reply_counts: HashMap<Uuid, usize> = HashMap::new();
                let mut active_thread_replies = 0usize;
                all.iter().any(|m| {
                    if !m.pending_outbox && !keep_set.contains(&m.channel_id) { return true; }
                    if m.pending_outbox { return false; }
                    if m.parent_id.is_none() {
                        let c = root_counts.entry(m.channel_id).or_insert(0);
                        *c += 1;
                        return *c > root_limit(m.channel_id);
                    }
                    if active_root.is_some() && m.parent_id == active_root {
                        active_thread_replies += 1;
                        return active_thread_replies > active_thread_reply_limit;
                    }
                    let rc = reply_counts.entry(m.channel_id).or_insert(0);
                    *rc += 1;
                    *rc > reply_limit(m.channel_id)
                })
            });
            if needs_evict {
                let mut evicted_keys = HashSet::new();
                self.messages.update(|all| {
                    all.retain(|m| {
                        let keep_ch = m.pending_outbox || keep_set.contains(&m.channel_id);
                        if !keep_ch {
                            evicted_keys.insert(m.id);
                            evicted_keys.insert(m.stable_key());
                            if let Some(ck) = m.client_key {
                                evicted_keys.insert(ck);
                            }
                        }
                        keep_ch
                    });
                    let (mut root_counts, mut reply_counts, mut active_thread_replies, mut keep) = (
                        HashMap::<Uuid, usize>::new(),
                        HashMap::<Uuid, usize>::new(),
                        0usize,
                        vec![true; all.len()],
                    );
                    for (idx, m) in all.iter().enumerate().rev() {
                        if m.pending_outbox || active_root == Some(m.id) { continue; }
                        if m.parent_id.is_none() {
                            let c = root_counts.entry(m.channel_id).or_insert(0);
                            *c += 1;
                            if *c > root_limit(m.channel_id) { keep[idx] = false; }
                        } else if active_root.is_some() && m.parent_id == active_root {
                            active_thread_replies += 1;
                            if active_thread_replies > active_thread_reply_limit { keep[idx] = false; }
                        } else {
                            let rc = reply_counts.entry(m.channel_id).or_insert(0);
                            *rc += 1;
                            if *rc > reply_limit(m.channel_id) { keep[idx] = false; }
                        }
                    }
                    let mut it = keep.into_iter();
                    all.retain(|m| {
                        let k = it.next().unwrap_or(true);
                        if !k {
                            evicted_keys.insert(m.id);
                            evicted_keys.insert(m.stable_key());
                            if let Some(ck) = m.client_key {
                                evicted_keys.insert(ck);
                            }
                        }
                        k
                    });
                });
                if !evicted_keys.is_empty() {
                    let secondary = self.collect_retained_secondary_msg_keys();
                    evicted_keys.retain(|k| !secondary.contains(k));
                    self.prune_message_metadata_maps(&evicted_keys);
                }
            }
        }
        pub(crate) fn enforce_channel_ram_cap(self, channel_id: Uuid) {
            // Never evict older history pages while a message jump is actively resolving
            // or scrolling in this channel (prevents infinite load-older/evict loops).
            if self.active_channel_id.get_untracked() == channel_id
                && (self.scroll_to_message_request.get_untracked().is_some()
                    || self.jump_context_loading.get_untracked().is_some())
            {
                return;
            }
            let active_root = self.active_thread_root_id.get_untracked();
            let pin_scroll = self.scroll_to_message_request.get_untracked();
            let pin_hi = self.highlighted_message_id.get_untracked();
            let pin_th = self.thread_scroll_to_message_request.get_untracked();
            let ch_cap = if self.active_channel_id.get_untracked() == channel_id {
                MAX_MESSAGES_PER_CHANNEL_IN_RAM * 2
            } else {
                MAX_MESSAGES_PER_CHANNEL_IN_RAM
            };
            let active_thread_cap = MAX_MESSAGES_PER_CHANNEL_IN_RAM * 2;
            let mut evicted_keys = HashSet::new();
            self.messages.update(|all| {
                let (mut roots, mut replies, mut active_thread_replies) = (0usize, 0usize, 0usize);
                let mut keep = vec![true; all.len()];
                let mut trimmed = false;
                for (idx, m) in all.iter().enumerate().rev() {
                    if m.channel_id != channel_id
                        || m.pending_outbox
                        || active_root == Some(m.id)
                        || pin_scroll == Some(m.id)
                        || pin_hi == Some(m.id)
                        || pin_th == Some(m.id)
                    {
                        continue;
                    }
                    if m.parent_id.is_none() {
                        roots += 1;
                        if roots > ch_cap {
                            keep[idx] = false;
                            trimmed = true;
                        }
                    } else if active_root.is_some() && m.parent_id == active_root {
                        active_thread_replies += 1;
                        if active_thread_replies > active_thread_cap {
                            keep[idx] = false;
                            trimmed = true;
                        }
                    } else {
                        replies += 1;
                        if replies > ch_cap {
                            keep[idx] = false;
                            trimmed = true;
                        }
                    }
                }
                if trimmed {
                    let mut it = keep.into_iter();
                    all.retain(|m| {
                        let k = it.next().unwrap_or(true);
                        if !k {
                            evicted_keys.insert(m.id);
                            evicted_keys.insert(m.stable_key());
                            if let Some(ck) = m.client_key {
                                evicted_keys.insert(ck);
                            }
                        }
                        k
                    });
                }
            });
            if !evicted_keys.is_empty() {
                let secondary = self.collect_retained_secondary_msg_keys();
                evicted_keys.retain(|k| !secondary.contains(k));
                self.prune_message_metadata_maps(&evicted_keys);
            }
        }
        fn apply_effective_locale_local(self, locale: Locale) {
            let prev = self.locale.get_untracked();
            if prev == locale { return; }
            let local_now = chrono::Local::now();
            batch(|| {
                self.locale.set(locale);
                for sig in [self.messages, self.saved_items, self.later_items, self.pinned_items, self.mentions_list, self.threads_list, self.search_results] {
                    if !sig.with_untracked(Vec::is_empty) {
                        sig.update(|list| { for m in list { m.date_group = format_date_divider_local(locale, m.created_at, local_now); } });
                    }
                }
                if !self.audit_logs.with_untracked(Vec::is_empty) {
                    self.audit_logs.update(|logs| {
                        for log in logs {
                            log.verb_key = live_api::audit_action_label(locale, &log.event_code);
                            if let Some(dt) = log.created_at_dt {
                                log.timestamp = format_local_short_datetime(locale, dt);
                                log.date_group = format_local_date(locale, dt);
                            }
                        }
                    });
                }
                if !self.members.with_untracked(Vec::is_empty) {
                    self.members.update(|mems| { for m in mems { if let Some(dt) = m.last_active_at { m.last_active = format_local_short_datetime(locale, dt); } } });
                }
                if !self.workspace_invites.with_untracked(Vec::is_empty) {
                    self.workspace_invites.update(|invs| { for inv in invs { if let Some(dt) = inv.expires_at_dt { inv.expires_at = format_local_short_datetime(locale, dt); } } });
                }
                for sig in [self.export_jobs, self.personal_export_jobs] {
                    if !sig.with_untracked(Vec::is_empty) {
                        sig.update(|jobs| {
                            for j in jobs {
                                if let Some(dt) = j.created_at_dt {
                                    j.created_label = format_local_short_datetime(locale, dt);
                                }
                                if let Some(exp) = j.expires_at_dt {
                                    let hrs = (exp - Utc::now()).num_hours().max(0);
                                    j.expires_label = oarchat_i18n::t_plural(locale, "exportExpiresHours", hrs, &[]);
                                }
                            }
                        });
                    }
                }
                if !self.siem_tokens.with_untracked(Vec::is_empty) {
                    self.siem_tokens.update(|toks| {
                        for t in toks {
                            if let Some(dt) = t.last_used_at_dt {
                                t.last_used_label = format_local_short_datetime(locale, dt);
                            }
                        }
                    });
                }
                if !self.import_jobs.with_untracked(Vec::is_empty) {
                    self.import_jobs.update(|jobs| {
                        for j in jobs {
                            if let Some(dt) = j.created_at_dt {
                                j.created_label = format_local_short_datetime(locale, dt);
                            }
                            if let Some(dt) = j.completed_at_dt {
                                j.completed_label = Some(format_local_short_datetime(locale, dt));
                            }
                        }
                    });
                }
            });
        }
        pub fn apply_locale_preference_local(self, pref: LocalePreference) {
            if self.locale_preference.get_untracked() != pref {
                self.locale_preference.set(pref);
            }
            let _ = nsh_core::storage::Storage::set_item("oarchat.pref.locale", pref.storage_tag());
            let resolved = resolve_locale_preference(pref);
            self.apply_effective_locale_local(resolved);
        }
        pub fn apply_resolved_system_locale(self, resolved: Locale) {
            if self.locale_preference.get_untracked() == LocalePreference::System {
                self.apply_effective_locale_local(resolved);
            }
        }
        pub fn apply_locale_local(self, locale: Locale) {
            self.apply_locale_preference_local(LocalePreference::from(locale));
        }
        fn reset_composer_ephemeral_preserving_attachments(self) {
            set_defaults!(
                self.composer_draft, self.composer_mentions, self.composer_selection, self.composer_composing,
                self.composer_large_paste, self.composer_expanded, self.composer_auto_convert_undo,
                self.editing_message_id, self.editing_original_body, self.stashed_pre_edit_draft,
                self.inline_editing_message_id, self.inline_edit_draft, self.inline_edit_original_body, self.inline_edit_composing, self.inline_edit_in_thread,
                self.highlighted_message_id, self.scroll_to_message_request, self.jump_context_loading,
            );
            if !self.multi_select_ids.with_untracked(HashSet::is_empty) { self.multi_select_ids.set(HashSet::new()); }
        }
        fn reset_composer_ephemeral(self) {
            self.discard_composer_attachments_and_uploads(ComposerScope::Main);
            self.reset_composer_ephemeral_preserving_attachments();
        }
        fn reset_command_palette(self, open: bool) {
            self.search_seq.set(self.search_seq.get_untracked().wrapping_add(1));
            set_defaults!(self.search_results, self.command_query, self.command_channel_filter, self.command_sender_filter, self.command_selected_index, self.command_search_loading, self.command_palette_filter_menu_open);
            self.command_category.set(SearchCategory::All);
            self.command_palette_open.set(open);
        }
        fn reset_workspace_data_and_caches(self, preserve_own_avatar: Option<Uuid>) {
            self.reset_workspace_data_and_caches_inner(
                preserve_own_avatar,
                !self.local_demo_active.get_untracked(),
            );
        }
        fn reset_workspace_data_and_caches_inner(
            self,
            preserve_own_avatar: Option<Uuid>,
            hydrate_tombstones: bool,
        ) {
            self.bump_workspace_generation();
            self.invalidate_jump_context_requests();
            self.message_edit_versions.with(HashMap::clear);
            self.message_edit_confirmed_base.with(HashMap::clear);
            self.message_edit_last_confirmed_ver.with(HashMap::clear);
            self.known_workspace_file_hashes.with(HashSet::clear);
            self.known_workspace_file_sizes.with(HashSet::clear);
            self.instant_reused_file_ids.set(HashSet::new());
            self.inline_snippet_inflight.with(HashSet::clear);
            self.local_snippet_bodies.with(HashMap::clear);
            self.export_poll_gen.set(self.export_poll_gen.get_untracked().wrapping_add(1));
            self.import_poll_gen.set(self.import_poll_gen.get_untracked().wrapping_add(1));
            self.import_wizard_upload_seq.set(self.import_wizard_upload_seq.get_untracked().wrapping_add(1));
            self.bump_bot_form_avatar_upload_seq();
            self.active_channel_id.set(Uuid::nil());
            self.replace_online_users(HashSet::new());
            set_defaults!(
                self.mobile_chat_open, self.channels, self.messages, self.members, self.pinned_items,
                self.pinned_meta, self.pinned_loading,
                self.mentions_list, self.mentions_meta, self.mentions_loading, self.mentions_unread_only,
                self.mentions_channel_filter, self.mobile_dms_unread_only, self.channel_drafts,
                self.threads_list, self.threads_meta, self.followed_thread_ids, self.threads_loading,
                self.thread_replies_loading_root, self.thread_replies_fetching_root, self.thread_show_scroll_to_bottom,
                self.thread_unread_below_count, self.thread_scroll_to_message_request,
                self.jump_context_loading, self.channel_has_newer_gap,
                self.thread_scroll_to_bottom_animate, self.scroll_to_bottom_animate,
                self.threads_marking_all_read, self.threads_channel_filter, self.threads_search_query,
                self.threads_mobile_search_open, self.saved_ids, self.later_ids, self.saved_items,
                self.saved_meta, self.saved_loading,
                self.later_items, self.later_meta, self.later_loading, self.billing_summary, self.workspace_billing,
                self.billing_loading, self.billing_error, self.billing_busy_action,
                self.history_loading, self.history_load_error, self.history_more_confirmed, self.pending_unread_read_seq,
                self.billing_user_selected_yearly, self.workspace_files, self.workspace_invites,
                self.files_loading, self.files_loading_more, self.files_has_more, self.files_load_error,
                self.files_cursor_created_at, self.files_cursor_id,
                self.files_channel_filter, self.files_only_mine, self.files_search_query,
                self.files_downloading_ids, self.files_deleting_ids,
                self.invites_loading, self.invites_creating_quick, self.invites_resending_id,
                self.invites_history_expanded, self.invite_link_error, self.invites_drawer_expanded,
                self.settings_member_query,
                self.audit_logs, self.audit_query, self.audit_has_more, self.audit_last_id,
                self.audit_expanded_id, self.audit_show_raw_json, self.audit_loading, self.audit_load_error,
                self.audit_exporting, self.audit_system_only, self.audit_expanded_ids,
                self.audit_raw_json_ids, self.channel_categories, self.sidebar_drop_target, self.channel_directory,
                self.collapsed_link_previews, self.code_block_wrap_ids, self.copied_code_block_ids,
                self.pending_outbox_grace_ids,
                self.code_block_expanded_ids, self.details_expanded_ids, self.revealed_spoiler_ids,
                self.composer_large_paste, self.composer_expanded, self.composer_auto_convert_undo,
                self.expanded_long_messages, self.inline_snippet_previews,
                self.unfurl_inflight, self.workspace_menu_open, self.user_menu_source, self.thread_unread_counts, self.pending_oauth_pkce,
                self.reply_targets, self.channel_scroll_anchors,
                self.export_jobs, self.export_consent, self.siem_tokens, self.import_jobs, self.import_preview,
                self.import_wizard_loading, self.import_wizard_active_job_id,
                self.import_slack_token_input, self.import_passphrase_input, self.import_reports_cache,
                self.new_export_passphrase_input, self.new_siem_token_name_input,
                self.new_channel_name, self.new_channel_topic, self.new_channel_private,
                self.new_channel_category_id, self.new_channel_member_ids, self.new_channel_member_query,
                self.workspace_guests, self.guests_loading, self.guest_invite_email,
                self.guest_invite_name, self.guest_invite_channel_ids, self.guest_invite_busy,
                self.integration_templates, self.integration_target_channel_id,
                self.integration_secret_input, self.integration_created_url, self.integration_busy,
                self.sso_config, self.sso_protocol, self.sso_enabled, self.sso_enforce,
                self.sso_domains_input, self.sso_oidc_issuer, self.sso_oidc_client_id,
                self.sso_oidc_client_secret, self.sso_oidc_auth_url, self.sso_oidc_token_url,
                self.sso_oidc_jwks_uri, self.sso_saml_idp_entity, self.sso_saml_sso_url,
                self.sso_saml_cert, self.sso_wl_title, self.sso_wl_subtitle, self.sso_wl_logo,
                self.sso_wl_hide_brand, self.sso_busy, self.scim_tokens, self.scim_token_name_input,
                self.scim_last_created_token, self.scim_busy, self.workspace_subview, self.meeting_cards, self.notebook_cards, self.analytics_cards, self.monitor_cards, self.issue_cards,
                self.structured_cards, self.email_metas, self.internal_only_msg_ids, self.message_icon_emojis,
                self.ephemeral_messages, self.card_action_inflight, self.email_reply_open_msg, self.email_reply_draft,
                self.email_reply_busy, self.channel_integrations_tab, self.channel_email_inboxes,
                self.email_inbox_domains_draft, self.email_inbox_busy, self.scheduled_messages,
                self.scheduled_messages_loading, self.composer_schedule_menu_open, self.schedule_draft_text,
                self.schedule_draft_when, self.schedule_draft_recurrence, self.schedule_draft_ephemeral,
                self.schedule_draft_busy, self.workspace_bots, self.workspace_bots_loading,
                self.workspace_bots_error, self.custom_slash_commands,
                self.custom_slash_commands_loading, self.custom_slash_commands_error,
                self.developer_tab, self.developer_curl_tab, self.developer_docs_open,
                self.developer_docs_audience, self.developer_docs_lang,
                self.developer_docs_mobile_acc, self.bot_form_name, self.bot_form_emoji,
                self.bot_form_avatar_file_id, self.bot_form_avatar_uploading,
                self.bot_emoji_picker_open, self.bot_emoji_search,
                self.bot_form_desc, self.bot_form_scopes, self.bot_form_channel_ids,
                self.bot_form_enabled, self.bot_form_busy, self.bot_form_error,
                self.slash_form_cmd, self.slash_form_desc, self.slash_form_hint,
                self.slash_form_url, self.slash_form_ephemeral, self.slash_form_enabled,
                self.slash_form_busy, self.slash_form_error,
                self.apps_search_query,
            );
            self.apps_category_filter.set(WorkspaceAppCategory::All);
            self.apps_rail_popover_open.set(false);
            self.apps_pin_cap_notice.set(false);
            self.apps_mobile_search_open.set(false);
            self.apps_mobile_sheet_app.set(None);
            self.analytics.reset();
            self.monitor.reset();
            self.issues.reset();
            self.audit_category.set("all".to_string());
            self.audit_actor_filter.set("all".to_string());
            self.audit_time_filter.set("all".to_string());
            self.mobile_messages_segment.set(MobileMessagesSegment::Directs);
            self.threads_filter.set(ThreadsFilter::All);
            self.files_category.set(crate::attachments::WorkspaceFileCategory::All);
            self.files_sort.set(FilesSortOrder::Newest);
            self.files_view_mode.set(FilesViewMode::List);
            self.files_fetch_seq.set(self.files_fetch_seq.get_untracked().wrapping_add(1));
            self.files_search_seq.set(self.files_search_seq.get_untracked().wrapping_add(1));
            self.saved_fetch_seq.set(self.saved_fetch_seq.get_untracked().wrapping_add(1));
            self.import_wizard_step.set(1);
            self.reset_command_palette(false);
            self.email_inbox_sync
                .with(crate::integrations_api::EmailInboxSyncStore::clear_channels);
            self.bot_rotate_inflight.with(HashSet::clear);
            self.slash_rotate_inflight.with(HashSet::clear);
            self.pending_secret_overlays.with(VecDeque::clear);
            self.bump_cache_generation();
            if let Some(keep_fid) = preserve_own_avatar {
                self.resolved_file_urls.retain_with(|(fid, _), _| *fid == keep_fid, |u| revoke_blob_url_if_needed(u.as_str()));
                self.resolved_avatar_urls.retain_with(|fid, _| *fid == keep_fid, |u| revoke_blob_url_if_needed(u.as_str()));
                self.direct_url_expiries.with(|m| m.retain(|(fid, _), _| *fid == keep_fid));
            } else {
                self.resolved_file_urls.clear_with(|u| revoke_blob_url_if_needed(u.as_str()));
                self.resolved_avatar_urls.clear_with(|u| revoke_blob_url_if_needed(u.as_str()));
                self.direct_url_expiries.with(HashMap::clear);
            }
            self.file_url_inflight.with(HashSet::clear);
            self.file_url_negative_cache.with(TtlKeySet::clear);
            self.avatar_auto_retry_counts.with(HashMap::clear);
            self.avatar_retry_timer_armed.replace(false);
            self.media_active_count.replace(0);
            self.media_queue.with(VecDeque::clear);
            self.pending_live_media_resolutions.with(HashMap::clear);
            self.thumbhash_srcs.clear();
            self.resolved_media_dimensions.clear();
            self.video_poster_settled.clear();
            self.thumbhash_inflight.with(HashSet::clear);
            self.thumbhash_negative_cache.with(FifoSet::clear);
            self.thumbhash_queue.with(VecDeque::clear);
            self.thumbhash_drain_scheduled.replace(false);
            self.parsed_markdown_cache.clear();
            self.link_previews.clear_with(|p| {
                if let Some(ref img) = p.image_url {
                    revoke_blob_url_if_needed(img);
                }
                if let Some(ref av) = p.avatar_url {
                    revoke_blob_url_if_needed(av);
                }
            });
            self.unfurl_negative_cache.with(TtlKeySet::clear);
            self.unfurl_image_backoff.with(TtlKeySet::clear);
            self.pending_hide_direct_channels.with(HashSet::clear);
            self.pending_granted_channel_hints.with(HashMap::clear);
            // Preserve deleted-message tombstones across workspace switches (only wiped on
            // full account logout/switch) and re-hydrate persisted SQLite tombstones (L4).
            if hydrate_tombstones {
                crate::local_cache::hydrate_deleted_tombstones(self);
            }
            self.unfurl_active_count.replace(0);
            self.unfurl_queue.with(VecDeque::clear);
            self.link_preview_remote_images.with(HashMap::clear);
            self.link_preview_remote_avatars.with(HashMap::clear);
            self.unfurl_image_inflight.with(HashSet::clear);
            self.unfurl_avatar_inflight.with(HashSet::clear);
            self.unfurl_image_active_count.replace(0);
            self.unfurl_image_queue.with(VecDeque::clear);
            self.inline_snippet_previews.set(HashMap::new());
            self.inline_snippet_inflight.with(HashSet::clear);
            self.local_snippet_bodies.with(HashMap::clear);
            self.qr_svg_cache.with(ByteBoundedLru::clear);
            self.recent_channel_lru.with(VecDeque::clear);
            self.channel_notify_sync.with(HashMap::clear);
            self.channel_notify_inflight_token.with(HashMap::clear);
            self.channel_read_sync.with(HashMap::clear);
            self.thread_read_sync.with(HashMap::clear);
            self.pin_sync.with(HashMap::clear);
            self.ws_pin_state_seq.with(HashMap::clear);
            self.latest_channel_nav_seq.replace(0);
            self.draft_dirty.replace(false);
            self.known_nonempty_draft_channels.with(HashSet::clear);
            self.discard_all_stashed_attachment_drafts(true);
            self.clear_active_channel_ephemeral_state(None);
            self.close_workspace_scoped_overlay();
            self.notebook.reset_for_workspace_switch();
            self.support.reset_for_workspace_switch();
        }
        pub(crate) fn is_channel_purged_untracked(self, channel_id: Uuid) -> bool {
            let purge_seq = self
                .channel_purge_seq
                .with(|m| m.get(&channel_id).copied().unwrap_or(0));
            if purge_seq == 0 {
                return false;
            }
            let rejoin_seq = self
                .channel_rejoin_seq
                .with(|m| m.get(&channel_id).copied().unwrap_or(0));
            purge_seq > rejoin_seq
        }
        fn clear_sensitive_auth_inputs_inner(self, preserve_deep_link_auth: bool) {
            if !preserve_deep_link_auth {
                crate::live_api_ext::clear_persisted_auth_pkce();
                set_defaults!(
                    self.auth_reset_token,
                    self.verify_code_input,
                    self.join_invite_code_input,
                    self.magic_link_token,
                    self.magic_link_preview,
                    self.magic_link_busy,
                    self.pending_sso_verifier,
                    self.pending_oauth_pkce,
                    self.sso_discover_result,
                );
            }
            set_defaults!(
                self.auth_password,
                self.auth_password_confirm,
                self.auth_show_password,
                self.auth_show_password_confirm,
                self.auth_register_code,
                self.auth_register_sending_code,
                self.auth_register_cooldown_secs,
                self.password_current_input, self.password_new_input,
                self.password_confirm_input, self.password_code_input,
                self.forgot_reset_confirm_pw, self.forgot_reset_show_pw, self.forgot_reset_show_confirm,
                self.import_slack_token_input, self.import_passphrase_input,
                self.new_export_passphrase_input, self.sso_oidc_client_secret,
                self.scim_last_created_token, self.integration_secret_input,
                self.integration_created_url,
            );
            self.auth_register_cooldown_gen.set(
                self.auth_register_cooldown_gen
                    .get_untracked()
                    .wrapping_add(1),
            );
            if !preserve_deep_link_auth {
                self.auth_register_step.set(1);
                self.forgot_reset_step.set(1);
                set_defaults!(
                    self.forgot_reset_sending,
                    self.forgot_reset_busy,
                    self.forgot_reset_feedback,
                    self.forgot_reset_go_register,
                    self.forgot_reset_cooldown_secs,
                    self.forgot_reset_cooldown_email,
                );
                self.forgot_reset_cooldown_gen.set(
                    self.forgot_reset_cooldown_gen.get_untracked().wrapping_add(1),
                );
                self.forgot_reset_req_seq.set(
                    self.forgot_reset_req_seq.get_untracked().wrapping_add(1),
                );
                self.email_verify_busy.set(false);
                self.email_verify_req_seq.set(
                    self.email_verify_req_seq.get_untracked().wrapping_add(1),
                );
            }
        }
        pub(crate) fn clear_sensitive_auth_inputs(self) {
            self.clear_sensitive_auth_inputs_inner(false);
        }
        pub fn has_active_unauthenticated_auth_flow(self) -> bool {
            if self.auth_stage.get_untracked() == AuthStage::Authenticated {
                return false;
            }
            !self.magic_link_token.with_untracked(|s| s.trim().is_empty())
                || self.magic_link_preview.with_untracked(Option::is_some)
                || self.magic_link_busy.get_untracked()
                || !self.auth_reset_token.with_untracked(|s| s.trim().is_empty())
                || !self.verify_code_input.with_untracked(|s| s.trim().is_empty())
                || !self.join_invite_code_input.with_untracked(|s| s.trim().is_empty())
                || self.pending_sso_verifier.with_untracked(Option::is_some)
                || self.pending_oauth_pkce.with_untracked(Option::is_some)
                || self.pending_unauth_auth_stage.with_untracked(Option::is_some)
                || self.pending_post_auth_action.with_untracked(Option::is_some)
                || self.auth_loading.get_untracked()
                || matches!(
                    self.overlay.get_untracked(),
                    Some(ActiveOverlay::ForgotPassword | ActiveOverlay::VerifyEmail)
                )
        }
        pub fn cancel_inflight_boot_restore_for_auth_deep_link(self) {
            if self.auth_stage.get_untracked() == AuthStage::Restoring {
                let next_gen = crate::local_cache::bump_session_generation();
                batch(|| {
                    self.session_generation.set(next_gen);
                    self.session_restore_inflight.replace((next_gen, false));
                    self.auth_loading.set(false);
                    self.auth_register_sending_code.set(false);
                    self.magic_link_busy.set(false);
                    self.auth_stage.set(AuthStage::SignIn);
                });
            }
        }
        pub(crate) fn capture_keychain_account_for_wipe(self) -> Option<(Uuid, String)> {
            let uid = self
                .current_user_id
                .get_untracked()
                .filter(|u| !u.is_nil())?;
            let origin = self
                .session_token_origin
                .with(|o| o.clone())
                .or_else(|| self.boot_snapshot_origin.with(|o| o.clone()))
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| self.api_base_url.get_untracked());
            Some((uid, origin))
        }
        fn wipe_user_scoped_memory(self) {
            let prev = self.capture_keychain_account_for_wipe();
            self.wipe_user_scoped_memory_for_account(prev, false, true, true);
        }
        fn wipe_user_scoped_memory_inner(
            self,
            preserve_deep_link_auth: bool,
            touch_disk_caches: bool,
            purge_disk_media_cache: bool,
        ) {
            let prev = self.capture_keychain_account_for_wipe();
            self.wipe_user_scoped_memory_for_account(
                prev,
                preserve_deep_link_auth,
                touch_disk_caches,
                purge_disk_media_cache,
            );
        }
        fn wipe_user_scoped_memory_for_account(
            self,
            prev_keychain_account: Option<(Uuid, String)>,
            preserve_deep_link_auth: bool,
            touch_disk_caches: bool,
            purge_disk_media_cache: bool,
        ) {
            self.wipe_user_scoped_memory_for_account_opts(
                prev_keychain_account,
                preserve_deep_link_auth,
                touch_disk_caches,
                purge_disk_media_cache,
                purge_disk_media_cache,
            );
        }
        fn wipe_user_scoped_memory_for_account_opts(
            self,
            prev_keychain_account: Option<(Uuid, String)>,
            preserve_deep_link_auth: bool,
            touch_disk_caches: bool,
            purge_disk_media_cache: bool,
            clear_notebook_queues: bool,
        ) {
            self.release_upload_item_previews(ComposerScope::Main, false);
            self.release_upload_item_previews(ComposerScope::Thread, false);
            self.discard_all_stashed_attachment_drafts(false);
            if touch_disk_caches && purge_disk_media_cache {
                crate::live_api_ext::purge_private_media_caches();
            }
            if touch_disk_caches
                && let Some((uid, origin)) = prev_keychain_account
                && !uid.is_nil()
            {
                if clear_notebook_queues {
                    crate::notebook_api::clear_keychain_for_account(uid, &origin);
                } else {
                    crate::notebook_api::clear_keychain_only_for_account(uid, &origin);
                }
            }
            self.notebook.reset_for_logout();
            self.support.reset_for_workspace_switch();
            crate::media_staging::dismiss_media_staging_and_cleanup(self);
            crate::media_staging::discard_all_stashed_media_staging(self);
            self.pending_media_auto_send.set(None);
            batch(|| {
                self.active_workspace_id.set(Uuid::nil());
                if touch_disk_caches {
                    self.clear_sensitive_auth_inputs_inner(preserve_deep_link_auth);
                } else {
                    set_defaults!(
                        self.auth_password,
                        self.auth_password_confirm,
                        self.auth_show_password,
                        self.auth_show_password_confirm,
                        self.auth_register_code,
                        self.password_current_input, self.password_new_input,
                        self.password_confirm_input, self.password_code_input,
                        self.forgot_reset_confirm_pw, self.forgot_reset_show_pw, self.forgot_reset_show_confirm,
                        self.import_slack_token_input, self.import_passphrase_input,
                        self.new_export_passphrase_input, self.sso_oidc_client_secret,
                        self.scim_last_created_token, self.integration_secret_input,
                        self.integration_created_url,
                    );
                }
                self.forgot_reset_cooldown_gen.set(
                    self.forgot_reset_cooldown_gen.get_untracked().wrapping_add(1),
                );
                self.forgot_reset_req_seq.set(
                    self.forgot_reset_req_seq.get_untracked().wrapping_add(1),
                );
                self.email_verify_busy.set(false);
                self.email_verify_req_seq.set(
                    self.email_verify_req_seq.get_untracked().wrapping_add(1),
                );
                self.email_verify_cooldown_gen.set(
                    self.email_verify_cooldown_gen.get_untracked().wrapping_add(1),
                );
                self.email_verify_req_seq.set(
                    self.email_verify_req_seq.get_untracked().wrapping_add(1),
                );
                set_defaults!(
                    self.auth_loading, self.auth_register_sending_code, self.magic_link_busy,
                    self.forgot_reset_sending, self.forgot_reset_busy,
                    self.forgot_reset_feedback, self.forgot_reset_go_register,
                    self.forgot_reset_cooldown_secs, self.forgot_reset_cooldown_email,
                    self.current_user_name, self.current_user_email, self.current_user_email_verified,
                    self.current_user_title, self.current_user_status, self.current_user_status_emoji,
                    self.current_user_status_text, self.current_user_status_expires_at,
                    self.current_user_avatar_url, self.current_avatar_preset, self.current_avatar_preset_file_id,
                    self.pending_email_verify_refresh, self.reopen_change_password_after_verify,
                    self.email_verify_cooldown_secs, self.email_verify_busy, self.email_verify_feedback,
                    self.password_busy, self.password_sending_code, self.password_cooldown_secs,
                    self.password_error, self.password_info,
                    self.profile_edit_input, self.profile_edit_busy, self.profile_edit_error,
                    self.sessions_loading, self.sessions_error, self.sessions_revoking_others, self.sessions_revoking_ids,
                    self.avatar_picker_selected_id, self.avatar_picker_busy, self.avatar_picker_error,
                    self.avatar_crop_dims, self.avatar_crop_rotation_turns, self.avatar_crop_busy, self.avatar_crop_error,
                    self.status_draft_emoji, self.status_draft_text, self.status_draft_expiry_key,
                    self.status_draft_existing_expiry, self.status_editor_busy, self.status_editor_error,
                    self.emoji_picker_for_status, self.notification_permission_denied, self.quiet_hours,
                    self.focus_mode,
                    self.unifiedpush_endpoint_input, self.unifiedpush_saved_endpoint,
                    self.unifiedpush_busy, self.vapid_push_enabled, self.vapid_public_key,
                    self.invite_email_input, self.invite_email_note_input,
                    self.invite_link_note_input, self.invite_email_chips, self.invite_email_banner,
                    self.invite_link_error, self.invite_show_link_options, self.workspaces,
                    self.active_sessions, self.uploading_files, self.upload_items,
                    self.thread_pending_attachments, self.thread_upload_items,
                    self.thread_formatting_bar_open, self.thread_emoji_open, self.emoji_picker_for_thread,
                    self.mention_picker_query, self.mention_picker_online_only, self.mention_picker_for_thread,
                    self.mention_picker_multi_select, self.mention_picker_selected_ids,
                    self.composer_mention_manual_open, self.thread_mention_manual_open,
                    self.settings_open, self.mobile_settings_detail_open, self.mobile_settings_direct_detail,
                    self.markdown_source_mode, self.quiet_hours, self.focus_mode,
                    self.emoji_skin_tone, self.reaction_picker_anchor, self.formatting_bar_open,
                    self.privacy_export_dm_consent, self.personal_export_jobs, self.export_consent,
                    self.local_cache_size_bytes, self.advanced_resyncing,
                );
                self.thread_unread_counts.set(HashMap::new());
                self.external_channel_unread_counts.set(HashMap::new());
                self.emoji_memory_records.with(Vec::clear);
                self.emoji_memory_loaded_user.replace(None);
                self.emoji_skin_tone_dirty.replace(false);
                self.emoji_skin_tone_updated_ms.replace(0);
                self.emoji_sync_gen.replace(0);
                self.emoji_sync_inflight.replace(None);
                self.emoji_sync_pending.replace(false);
                self.recent_emojis.set(default_recent_emojis());
                self.density.set(MessageDensity::Cozy);
                self.notify_scope.set("mentions".to_string());
                self.desktop_notifications_enabled.set(true);
                self.auto_follow_threads.set(true);
                self.enter_to_send.set(true);
                self.link_previews_enabled.set(true);
                self.privacy_show_online.set(true);
                self.privacy_typing_indicators.set(true);
                self.composer_typing_last.replace((Uuid::nil(), 0));
                self.workspaces_list_sync_seq.replace(0);
                self.workspace_revoke_seq.with(HashMap::clear);
                self.recently_deleted_message_ids.with(FifoSet::clear);
                self.workspace_channels_sync_seq.with(HashMap::clear);
                self.workspace_wildcard_grant_seq.with(HashMap::clear);
                self.pending_invite_switch.replace(None);
                self.latest_invite_req_seq.replace(0);
                self.latest_channel_nav_seq.replace(0);
                self.known_workspace_channels.with(HashMap::clear);
                self.workspace_hydration_count.replace(0);
                self.channel_purge_seq.with(HashMap::clear);
                self.channel_rejoin_seq.with(HashMap::clear);
                self.focus_timer_gen.with(|g| *g = g.wrapping_add(1));
                self.status_timer_gen.with(|g| *g = g.wrapping_add(1));
                self.channel_notify_inflight_token.with(HashMap::clear);
                self.channel_notify_sync.with(HashMap::clear);
                self.channel_notify_levels.with(HashMap::clear);
                self.notification_click_targets.with(VecDeque::clear);
                self.pending_notification_jump.replace(None);
                self.pending_support_deep_link.replace(None);
                self.invalidate_jump_context_requests();
                self.message_edit_versions.with(HashMap::clear);
                self.message_edit_confirmed_base.with(HashMap::clear);
                self.message_edit_last_confirmed_ver.with(HashMap::clear);
                self.channel_read_sync.with(HashMap::clear);
                self.thread_read_sync.with(HashMap::clear);
                self.pin_sync.with(HashMap::clear);
                self.ws_pin_state_seq.with(HashMap::clear);
                self.orphan_file_deletes.with(HashMap::clear);
                self.orphan_file_delete_queue.with(VecDeque::clear);
                self.orphan_file_delete_draining.replace(false);
                self.active_upload_remote_files.with(HashMap::clear);
                self.pref_sync_gen.replace(0);
                self.pref_sync_inflight.replace(None);
                self.pref_sync_pending.replace(false);
                self.preferences_authoritative.replace(false);
                self.dm_consent_gen.replace(0);
                self.dm_consent_inflight.replace(false);
                self.dm_consent_inflight_sgen.replace(None);
                self.dm_consent_desired.replace(None);
                self.dm_consent_confirmed.replace(None);
                self.rail_view.set(RailView::Home);
                self.active_workspace_app.set(None);
                self.pinned_rail_apps.set(Vec::new());
                self.apps_search_query.set(String::new());
                self.apps_category_filter.set(WorkspaceAppCategory::All);
                self.apps_sidebar_collapsed.set(false);
                self.apps_switcher_menu_open.set(false);
                self.apps_rail_popover_open.set(false);
                self.apps_pin_cap_notice.set(false);
                self.apps_view_mode.set(AppsViewMode::Grid);
                self.apps_mobile_search_open.set(false);
                self.apps_mobile_sheet_app.set(None);
                self.home_views_folded.set(false);
                self.reset_workspace_data_and_caches_inner(None, touch_disk_caches);
                let keep_auth_overlay = preserve_deep_link_auth
                    && matches!(
                        self.overlay.get_untracked(),
                        Some(ActiveOverlay::ForgotPassword | ActiveOverlay::VerifyEmail)
                    );
                if !keep_auth_overlay {
                    self.close_overlay();
                }
            });
        }
        pub fn apply_user_dto(self, user: &UserDto) {
            let prev_uid = self.current_user_id.get_untracked();
            batch(|| {
                if prev_uid.is_some() && prev_uid != Some(user.id) {
                    self.session_generation.set(crate::local_cache::bump_session_generation());
                    live_api::clear_ws_outbound_tx();
                    crate::local_cache::clear_all_local_data();
                    self.wipe_user_scoped_memory();
                }
                self.current_user_id.set(Some(user.id));
                self.hydrate_emoji_memory_for_user(Some(user.id));
                let cur_origin = normalize_api_origin(&self.api_base_url.get_untracked());
                crate::local_cache::bind_cache_owner_for_origin(user.id, &cur_origin);
                self.current_user_name.set(user.display_name.clone());
                self.current_user_email.set(user.email.clone());
                self.current_user_email_verified.set(user.email_verified);
                self.apply_user_profile_update(
                    user.id,
                    user.display_name.clone(),
                    user.avatar_file_id,
                    user.title.clone(),
                );
            });
        }
        /// Full cross-account / cross-origin isolation wipe reused by manual login,
        /// native credential restore, and Web `/v1/me` verification. Preserves the
        /// caller's newly validated tokens/credentials while atomically discarding
        /// all previous user-scoped RAM state, boot/sidebar snapshots, and local cache.
        pub(crate) fn wipe_for_account_or_origin_switch(self) -> u64 {
            let prev_account = self.capture_keychain_account_for_wipe();
            let next_gen = crate::local_cache::bump_session_generation();
            batch(|| {
                self.session_generation.set(next_gen);
                self.max_message_chars.set(DEFAULT_MAX_MESSAGE_CHARS);
                self.max_draft_chars.set(DEFAULT_MAX_MESSAGE_CHARS);
                set_defaults!(self.current_user_id, self.ws_connected, self.ws_connecting, self.session_restoring, self.session_restore_backoff_pending, self.connection_grace_active, self.ws_syncing_visible, self.ws_consecutive_failures);
                self.connection_grace_gen.with(|g| *g = g.wrapping_add(1));
                self.ws_syncing_gen.with(|g| *g = g.wrapping_add(1));
                self.ws_probe_gen.with(|g| *g = g.wrapping_add(1));
                self.session_identity_verified.set(!self.live_mode.get_untracked());
                self.ws_generation.set(self.ws_generation.get_untracked().wrapping_add(1));
                self.boot_restored_optimistically.replace(false);
                self.boot_snapshot_origin.replace(None);
                self.session_restore_inflight.replace((next_gen, false));
                self.session_restore_retry_attempt.replace(0);
                self.session_restore_retry_actions_visible.set(false);
                self.session_token_origin.replace(None);
                self.deep_link_pinned_origin.replace(None);
                self.last_active_channels.with(HashMap::clear);
                live_api::clear_ws_outbound_tx();
                crate::local_cache::clear_all_local_data();
                clear_all_boot_snapshots();
                self.wipe_user_scoped_memory_for_account(prev_account, false, true, true);
            });
            next_gen
        }
        pub fn apply_auth_response(self, data: AuthResponse) {
            let prev_uid = self.current_user_id.get_untracked();
            let cur_origin = normalize_api_origin(&self.api_base_url.get_untracked());
            let prev_origin = self.boot_snapshot_origin.with(|o| o.clone());
            let origin_changed = prev_origin
                .as_deref()
                .is_some_and(|p| !p.is_empty() && !cur_origin.is_empty() && p != cur_origin);
            let refresh_tok = (!data.refresh_token.is_empty()).then(|| data.refresh_token.clone());
            let user_id = data.user.id;
            let disk_mismatch = load_boot_snapshot().is_some_and(|snap| {
                snap.user_id != user_id
                    || (!cur_origin.is_empty()
                        && normalize_api_origin(&snap.api_base_url) != cur_origin)
            });
            let needs_wipe =
                (prev_uid.is_some() && prev_uid != Some(user_id)) || origin_changed || disk_mismatch;
            let next_gen = if needs_wipe {
                self.wipe_for_account_or_origin_switch()
            } else {
                crate::local_cache::bump_session_generation()
            };
            batch(|| {
                self.session_generation.set(next_gen);
                self.boot_restored_optimistically.replace(false);
                self.boot_snapshot_origin.replace(None);
                self.session_restore_inflight.replace((next_gen, false));
                self.session_restoring.set(false);
                self.session_restore_backoff_pending.set(false);
                self.ws_consecutive_failures.set(0);
                self.session_restore_retry_attempt.replace(0);
                self.session_restore_retry_actions_visible.set(false);
                self.session_token_origin.replace((!cur_origin.is_empty()).then_some(cur_origin.clone()));
                self.deep_link_pinned_origin.replace(None);
                self.session_identity_verified.set(true);
                crate::local_cache::bind_cache_owner_for_origin(user_id, &cur_origin);
                if !data.token.is_empty() { self.access_token.set(Some(data.token.clone())); }
                self.refresh_token.set(refresh_tok.clone());
                self.apply_user_dto(&data.user);
                self.clear_sensitive_auth_inputs();
                let list: Vec<WorkspaceItem> = data.workspaces.into_iter().map(|w| WorkspaceItem::new_member(w.id, w.name, w.slug)).collect();
                let cur_ws = self.active_workspace_id.get_untracked();
                let matching_snap = (!needs_wipe && cur_ws.is_nil())
                    .then(load_boot_snapshot)
                    .flatten()
                    .filter(|snap| {
                        snap.user_id == user_id
                            && !cur_origin.is_empty()
                            && normalize_api_origin(&snap.api_base_url) == cur_origin
                    });
                if let Some(ref snap) = matching_snap
                    && self.last_active_channels.with(|m| m.is_empty())
                    && !snap.active_channel_ids.is_empty()
                {
                    self.last_active_channels.replace(snap.active_channel_ids.clone());
                }
                let remembered_ws = matching_snap
                    .as_ref()
                    .map(|s| s.active_workspace_id)
                    .filter(|id| !id.is_nil());
                let target_ws = list
                    .iter()
                    .find(|w| w.id == cur_ws)
                    .or_else(|| remembered_ws.and_then(|rid| list.iter().find(|w| w.id == rid)))
                    .or_else(|| list.first())
                    .cloned();
                if let Some(ws) = target_ws {
                    if ws.id != cur_ws {
                        let restored_ch = matching_snap
                            .as_ref()
                            .and_then(|s| s.active_channel_ids.get(&ws.id).copied())
                            .unwrap_or_default();
                        self.active_channel_id.set(restored_ch);
                    }
                    self.active_workspace_id.set(ws.id);
                    self.rename_workspace_input.set(ws.name);
                } else {
                    self.active_channel_id.set(Uuid::nil());
                    self.active_workspace_id.set(Uuid::nil());
                }
                self.workspaces.set(list);
                self.mark_workspaces_list_sync(crate::local_cache::next_cache_op_seq());
                if let Some(rt) = refresh_tok {
                    crate::local_cache::save_credentials_async(StoredCredentials {
                        refresh_token: rt.clone(), api_base_url: self.api_base_url.get_untracked(), user_id: Some(user_id),
                    });
                    #[cfg(target_arch = "wasm32")]
                    live_api::establish_web_session_cookie(self, rt);
                }
                nsh_core::storage::Storage::remove_item("oarchat.session.v1");
                clear_boot_signed_out();
                self.auth_loading.set(false);
                self.auth_register_sending_code.set(false);
                self.magic_link_busy.set(false);
                self.pending_unauth_auth_stage.set(None);
                self.auth_stage.set(AuthStage::Authenticated);
            });
            self.persist_boot_snapshot();
            self.consume_pending_post_auth_action();
        }
        pub fn set_pending_post_auth_action(self, action: Option<PendingPostAuthAction>) {
            crate::live_api_ext::persist_session_post_auth_action(action.as_ref());
            self.pending_post_auth_action.set(action);
        }
        /// Resolves the unauthenticated auth stage when boot restore falls back
        /// (e.g. cold-start landed on `#/register` -> `AuthStage::Register` instead of `SignIn`).
        /// Also clears a queued `CreateWorkspace` restore-only action so brand-new registration
        /// does not pop a redundant workspace creation modal.
        pub fn resolve_unauthenticated_auth_stage(self) -> AuthStage {
            let stage = self
                .pending_unauth_auth_stage
                .get_untracked()
                .filter(|s| matches!(s, AuthStage::SignIn | AuthStage::Register))
                .unwrap_or(AuthStage::SignIn);
            self.pending_unauth_auth_stage.set(None);
            if stage == AuthStage::Register {
                self.auth_register_step.set(1);
                if matches!(
                    self.pending_post_auth_action.get_untracked(),
                    Some(PendingPostAuthAction::CreateWorkspace)
                ) {
                    self.set_pending_post_auth_action(None);
                }
            }
            stage
        }
        /// Executes any deferred deep-link intent (e.g. `#/register` on an already-authenticated
        /// session -> open Create Workspace; `#/settings/billing` or paid plan -> open Billing).
        pub fn consume_pending_post_auth_action(self) {
            if self.auth_stage.get_untracked() != AuthStage::Authenticated {
                return;
            }
            let Some(action) = self.pending_post_auth_action.get_untracked() else {
                return;
            };
            self.set_pending_post_auth_action(None);
            match action {
                PendingPostAuthAction::CreateWorkspace => {
                    self.overlay.set(Some(ActiveOverlay::CreateWorkspace));
                }
                PendingPostAuthAction::OpenBilling { .. } => {
                    self.open_settings_section_direct(SettingsSection::Billing);
                    if self.live_mode.get_untracked() {
                        live_api::fetch_workspace_billing(self);
                    }
                }
                PendingPostAuthAction::VerifyEmail { token } => {
                    if !self.current_user_email_verified.get_untracked() {
                        self.close_overlay();
                        batch(|| {
                            self.pending_email_verify_refresh.set(false);
                            self.reopen_change_password_after_verify.set(false);
                            self.email_verify_feedback.set(None);
                            self.verify_code_input.set(token);
                            self.overlay.set(Some(ActiveOverlay::VerifyEmail));
                        });
                    }
                }
            }
        }
        fn clear_persisted_session_inner(self, preserve_deep_link_auth: bool) {
            let prev_account = self.capture_keychain_account_for_wipe();
            let next_gen = crate::local_cache::bump_session_generation();
            batch(|| {
                self.session_generation.set(next_gen);
                set_defaults!(self.access_token, self.refresh_token, self.current_user_id, self.ws_connected, self.ws_connecting, self.session_restoring, self.session_restore_backoff_pending, self.connection_grace_active, self.ws_syncing_visible, self.ws_consecutive_failures);
                self.connection_grace_gen.with(|g| *g = g.wrapping_add(1));
                self.ws_syncing_gen.with(|g| *g = g.wrapping_add(1));
                self.ws_probe_gen.with(|g| *g = g.wrapping_add(1));
                self.session_identity_verified.set(!self.live_mode.get_untracked());
                self.ws_generation.set(self.ws_generation.get_untracked().wrapping_add(1));
                self.boot_restored_optimistically.replace(false);
                self.boot_snapshot_origin.replace(None);
                self.session_restore_inflight.replace((next_gen, false));
                self.session_restore_retry_attempt.replace(0);
                self.session_restore_retry_actions_visible.set(false);
                self.session_token_origin.replace(None);
                self.deep_link_pinned_origin.replace(None);
                self.last_active_channels.with(HashMap::clear);
                live_api::clear_ws_outbound_tx();
                crate::local_cache::clear_credentials_async();
                nsh_core::storage::Storage::remove_item("oarchat.session.v1");
                clear_all_boot_snapshots();
                mark_boot_signed_out();
                crate::local_cache::clear_all_local_data();
                if !preserve_deep_link_auth {
                    self.set_pending_post_auth_action(None);
                }
                self.wipe_user_scoped_memory_for_account(prev_account, preserve_deep_link_auth, true, true);
            });
        }
        /// Enters a pure in-memory offline interactive demo workspace from a live
        /// server login screen (used when the connected server has `demo_enabled == false`
        /// and `demo_sandbox_mode == false`, e.g. production `api.oarchat.com`).
        /// Performs zero network requests and never mutates OS Keychain, boot snapshots,
        /// or SQLite local caches.
        pub fn enter_local_demo(self) {
            let next_gen = crate::local_cache::bump_session_generation();
            live_api::clear_ws_outbound_tx();
            let locale = self.locale.get_untracked();
            let prev_density = self.density.get_untracked();
            let seed = FixtureSeed::demo(locale);
            let online_ids: HashSet<Uuid> = seed
                .members
                .iter()
                .filter(|m| m.online)
                .map(|m| m.id)
                .collect();
            let ws_id = seed.ws_id;
            let ch_design = seed.ch_design;
            let me_id = seed.me_id;
            let ws_name = seed
                .workspaces
                .first()
                .map(|w| w.name.clone())
                .unwrap_or_default();
            let (me_name, me_email, me_title, me_avatar) = seed
                .members
                .first()
                .map(|m| {
                    (
                        m.display_name.clone(),
                        m.email.clone(),
                        m.title.clone(),
                        m.avatar_url.clone(),
                    )
                })
                .unwrap_or_default();
            let unparsed_md: Vec<((u64, u64), String)> = seed
                .messages
                .iter()
                .map(|m| (Self::markdown_content_key(&m.body), m.body.clone()))
                .collect();

            batch(|| {
                self.local_demo_active.set(true);
                self.live_mode.set(false);
                self.session_generation.set(next_gen);
                self.session_restore_inflight.replace((next_gen, false));
                self.session_restore_retry_attempt.replace(0);
                self.session_restore_retry_actions_visible.set(false);
                self.ws_generation
                    .set(self.ws_generation.get_untracked().wrapping_add(1));
                set_defaults!(
                    self.access_token,
                    self.refresh_token,
                    self.ws_connected,
                    self.ws_connecting,
                    self.session_restoring,
                    self.session_restore_backoff_pending,
                    self.connection_grace_active,
                    self.ws_syncing_visible,
                    self.ws_consecutive_failures,
                    self.auth_loading,
                    self.auth_status_banner,
                    self.auth_status_banner_is_error,
                    self.auth_status_banner_go_signin
                );
                self.wipe_user_scoped_memory_inner(false, false, false);
                self.density.set(prev_density);
                self.current_user_id.set(Some(me_id));
                self.current_user_name.set(me_name);
                self.current_user_email.set(me_email);
                self.current_user_email_verified.set(true);
                self.current_user_title.set(me_title);
                self.current_user_avatar_url.set(me_avatar);
                self.session_identity_verified.set(true);
                self.workspaces.set(seed.workspaces);
                self.active_workspace_id.set(ws_id);
                self.rename_workspace_input.set(ws_name);
                self.channels.set(seed.channels);
                self.active_channel_id.set(ch_design);
                self.members.set(seed.members);
                self.replace_online_users(online_ids);
                self.messages.set(seed.messages);
                self.saved_items.set(seed.saved_items);
                self.later_items.set(seed.later_items);
                self.pinned_items.set(seed.pinned_items);
                self.mentions_list.set(seed.mentions_list);
                self.threads_list.set(seed.threads_list);
                self.later_ids.set(seed.later_ids);
                self.saved_ids.set(seed.saved_ids);
                self.audit_logs.set(seed.audit_logs);
                self.workspace_files.set(seed.workspace_files);
                self.workspace_invites.set(seed.workspace_invites);
                self.active_sessions.set(seed.active_sessions);
                self.billing_summary.set(BillingSummary {
                    plan_name: "Cloud Team".into(),
                    plan_tier: "team".into(),
                    self_hosted_unrestricted: false,
                    active_seats: 12,
                    seat_limit: 50,
                    storage_used_mb: 142,
                    storage_limit_mb: 102_400,
                    renewal_date: "2027-01-01".into(),
                    status: "active".into(),
                });
                self.workspace_billing.set(Some(WorkspaceBillingState::new(
                    demo_workspace_billing(ws_id),
                )));
                self.export_consent.set(ExportConsentSummary {
                    consented_members: 2,
                    total_active_members: 3,
                });
                self.rail_view.set(RailView::Home);
                self.mobile_tab.set(MobileTab::Home);
                self.mobile_chat_open.set(false);
                self.right_panel.set(RightPanel::None);
                self.pad_sidebar_drawer_open.set(false);
                self.settings_open.set(false);
                self.auth_stage.set(AuthStage::Authenticated);
                self.notebook
                    .seed_demo_vault_and_notes(ws_id, Some(ch_design), me_id);
            });
            crate::message_stream::schedule_markdown_parse(self, unparsed_md);
        }
        /// Exits the pure in-memory offline demo workspace and restores live server
        /// sign-in mode cleanly without touching Keychain, boot snapshots, or SQLite.
        pub fn exit_local_demo(self) {
            let next_gen = crate::local_cache::bump_session_generation();
            let prev_density = self.density.get_untracked();
            live_api::clear_ws_outbound_tx();
            batch(|| {
                self.session_generation.set(next_gen);
                self.session_restore_inflight.replace((next_gen, false));
                self.session_restore_retry_attempt.replace(0);
                self.session_restore_retry_actions_visible.set(false);
                self.ws_generation
                    .set(self.ws_generation.get_untracked().wrapping_add(1));
                set_defaults!(
                    self.access_token,
                    self.refresh_token,
                    self.current_user_id,
                    self.ws_connected,
                    self.ws_connecting,
                    self.session_restoring,
                    self.session_restore_backoff_pending,
                    self.connection_grace_active,
                    self.ws_syncing_visible,
                    self.ws_consecutive_failures,
                    self.auth_loading,
                    self.auth_status_banner,
                    self.auth_status_banner_is_error,
                    self.auth_status_banner_go_signin,
                    self.auth_email,
                    self.rename_workspace_input
                );
                self.wipe_user_scoped_memory_inner(false, false, false);
                self.density.set(prev_density);
                self.rail_view.set(RailView::Home);
                self.mobile_tab.set(MobileTab::Home);
                self.mobile_chat_open.set(false);
                self.right_panel.set(RightPanel::None);
                self.pad_sidebar_drawer_open.set(false);
                self.local_demo_active.set(false);
                self.live_mode.set(true);
                self.session_identity_verified.set(false);
                self.auth_stage.set(AuthStage::SignIn);
            });
            self.toast_info("localDemoExitedToast");
        }
        pub fn clear_persisted_session(self) {
            self.clear_persisted_session_inner(false);
        }
        pub fn clear_persisted_session_preserving_auth_flow(self) {
            self.clear_persisted_session_inner(true);
        }
        /// Safely switches `api_base_url` for an unauthenticated/restoring session
        /// (e.g. a trusted deep-link arriving before sign-in completes). Cancels any
        /// in-flight restore generation, clears unverified credentials and cache
        /// before updating `api_base_url`, and exits `AuthStage::Restoring` into
        /// `AuthStage::SignIn` when switching to a different origin. Never mutates
        /// an already `Authenticated` session.
        pub fn switch_unauthenticated_api_origin(self, next_base_url: String) -> bool {
            if self.auth_stage.get_untracked() == AuthStage::Authenticated {
                return false;
            }
            let trimmed = next_base_url.trim().trim_end_matches('/').to_string();
            let target_canonical = normalize_api_origin(&trimmed);
            if target_canonical.is_empty() {
                return false;
            }
            let cur_raw = self.api_base_url.get_untracked();
            let cur_canonical = normalize_api_origin(&cur_raw);
            if cur_canonical == target_canonical {
                if self.auth_stage.get_untracked() == AuthStage::Restoring
                    || self.session_restore_inflight.with(|(_, active)| *active)
                {
                    self.deep_link_pinned_origin.replace(Some(target_canonical));
                }
                if cur_raw != trimmed {
                    self.api_base_url.set(trimmed);
                }
                return false;
            }
            let was_restoring = self.auth_stage.get_untracked() == AuthStage::Restoring;
            let has_pending_state = was_restoring
                || self.session_restore_inflight.with(|(_, active)| *active)
                || self.access_token.with_untracked(Option::is_some)
                || self.refresh_token.with_untracked(Option::is_some)
                || self.current_user_id.with_untracked(Option::is_some)
                || self.boot_restored_optimistically.with(|b| *b)
                || self.session_token_origin.with(|o| o.is_some())
                || self.pending_oauth_pkce.with_untracked(Option::is_some)
                || self.pending_sso_verifier.with_untracked(Option::is_some)
                || crate::live_api_ext::has_persisted_auth_pkce();
            if has_pending_state {
                let _ = self.wipe_for_account_or_origin_switch();
            } else {
                let next_gen = crate::local_cache::bump_session_generation();
                self.session_generation.set(next_gen);
                self.session_restore_inflight.replace((next_gen, false));
            }
            batch(|| {
                // Always clear every auth secret, password input, deep-link token/code,
                // persisted OAuth/SSO PKCE verifier, and active auth form/overlay across
                // every canonical API-origin change (F-8cb213853b, X-d84e567645).
                self.clear_sensitive_auth_inputs();
                set_defaults!(
                    self.access_token,
                    self.refresh_token,
                    self.oauth_providers,
                    self.pending_oauth_pkce,
                    self.pending_sso_verifier,
                    self.sso_discover_result,
                    self.magic_link_preview,
                    self.auth_loading,
                    self.auth_register_sending_code,
                    self.magic_link_busy,
                    self.session_restore_retry_actions_visible,
                    self.auth_status_banner,
                    self.auth_status_banner_is_error,
                    self.auth_status_banner_go_signin,
                    self.pending_unauth_auth_stage,
                    self.pending_post_auth_action,
                );
                if matches!(
                    self.overlay.get_untracked(),
                    Some(
                        ActiveOverlay::ForgotPassword
                            | ActiveOverlay::VerifyEmail
                            | ActiveOverlay::JoinWorkspace
                    )
                ) {
                    self.close_overlay();
                }
                self.session_token_origin.replace(None);
                self.deep_link_pinned_origin.replace(Some(target_canonical));
                self.api_base_url.set(trimmed);
                if self.auth_stage.get_untracked() != AuthStage::SignIn {
                    self.auth_stage.set(AuthStage::SignIn);
                }
            });
            true
        }
        /// Exits `AuthStage::Restoring` into `AuthStage::SignIn` after bounded
        /// temporary restore retries exhaust, when the user chooses to sign in
        /// manually from the restoring splash, or when native credential storage
        /// is temporarily unavailable (e.g. Linux without DBUS/secret-tool).
        /// Preserves Keychain credentials, local SQLite drafts/outbox/cache, and
        /// boot snapshots without marking `boot_signed_out`, while bumping
        /// `session_generation` and clearing transient unverified in-memory tokens
        /// so stale restore timers can never interfere with manual sign-in.
        pub fn exit_restoring_to_sign_in_preserving_local_data(self) -> u64 {
            let next_gen = crate::local_cache::bump_session_generation();
            batch(|| {
                self.session_generation.set(next_gen);
                self.session_restore_inflight.replace((next_gen, false));
                self.session_restoring.set(false);
                self.session_restore_backoff_pending.set(false);
                self.connection_grace_active.set(false);
                self.connection_grace_gen.with(|g| *g = g.wrapping_add(1));
                self.ws_syncing_visible.set(false);
                self.ws_syncing_gen.with(|g| *g = g.wrapping_add(1));
                self.ws_consecutive_failures.set(0);
                self.session_restore_retry_attempt.replace(0);
                self.session_token_origin.replace(None);
                self.session_identity_verified
                    .set(!self.live_mode.get_untracked());
                set_defaults!(
                    self.access_token,
                    self.refresh_token,
                    self.auth_loading,
                    self.auth_register_sending_code,
                    self.magic_link_busy,
                    self.session_restore_retry_actions_visible
                );
                if self.auth_stage.get_untracked() != AuthStage::Authenticated {
                    self.auth_stage.set(AuthStage::SignIn);
                }
            });
            next_gen
        }
        /// Transitions an authenticated or restoring session back to `AuthStage::SignIn`
        /// after a refresh 401 caused by an unsynced OS Keychain write failure (e.g. a
        /// rotated refresh token failed to flush before exit/restart). Wipes in-memory
        /// UI state, stops WS, clears stale Keychain credentials and boot snapshots,
        /// and clears the unsynced marker while PRESERVING the owner-scoped SQLite
        /// database (unsent offline outbox and drafts) so re-signing into the same
        /// account recovers local work (while a different account automatically resets
        /// SQLite via `reset_for_owner`).
        pub fn reauth_preserving_local_data(self) -> u64 {
            // Capture account identity and encrypt any dirty notebook notes + persist
            // the offline sync queue BEFORE wiping memory and clearing `current_user_id`.
            // Defer the SQLite/IDB note snapshot write until AFTER `bump_session_generation()`
            // so the async disk write runs under `next_gen` instead of being deterministically
            // dropped as a stale session generation (#027, W2b-15).
            let prev_account = self.capture_keychain_account_for_wipe();
            let reauth_notes = crate::notebook_api::flush_dirty_notes_for_reauth(self);
            let next_gen = crate::local_cache::bump_session_generation();
            batch(|| {
                self.session_generation.set(next_gen);
                set_defaults!(
                    self.access_token,
                    self.refresh_token,
                    self.current_user_id,
                    self.ws_connected,
                    self.ws_connecting,
                    self.session_restoring,
                    self.session_restore_backoff_pending,
                    self.connection_grace_active,
                    self.ws_syncing_visible,
                    self.ws_consecutive_failures
                );
                self.connection_grace_gen.with(|g| *g = g.wrapping_add(1));
                self.ws_syncing_gen.with(|g| *g = g.wrapping_add(1));
                self.ws_probe_gen.with(|g| *g = g.wrapping_add(1));
                self.session_identity_verified
                    .set(!self.live_mode.get_untracked());
                self.ws_generation
                    .set(self.ws_generation.get_untracked().wrapping_add(1));
                self.boot_restored_optimistically.replace(false);
                self.boot_snapshot_origin.replace(None);
                self.session_restore_inflight.replace((next_gen, false));
                self.session_restore_retry_attempt.replace(0);
                self.session_restore_retry_actions_visible.set(false);
                self.session_token_origin.replace(None);
                self.deep_link_pinned_origin.replace(None);
                self.last_active_channels.with(HashMap::clear);
                live_api::clear_ws_outbound_tx();
                crate::local_cache::clear_credentials_async();
                crate::local_cache::clear_unsynced_credential_write_marker();
                nsh_core::storage::Storage::remove_item("oarchat.session.v1");
                clear_all_boot_snapshots();
                self.wipe_user_scoped_memory_for_account_opts(prev_account.clone(), false, true, true, false);
                self.auth_stage.set(AuthStage::SignIn);
            });
            if !reauth_notes.is_empty()
                && let Some((uid, origin)) = prev_account
                && !uid.is_nil()
            {
                crate::local_cache::upsert_notebook_notes_for_owner_async(
                    next_gen,
                    Some(uid),
                    origin,
                    reauth_notes,
                );
            }
            next_gen
        }
        fn merge_updated_into_slot(slot: &mut ChatMessageItem, updated: &ChatMessageItem, saved: bool) {
            let mut merged = updated.clone();
            merged.saved = slot.saved || updated.saved || saved;
            for rx in &mut merged.reactions {
                if let Some(prev) = slot.reactions.iter().find(|p| p.emoji == rx.emoji) { rx.mine = rx.mine || prev.mine; }
            }
            *slot = merged;
        }
        fn sync_message_updated_in_secondary_lists(self, updated: &ChatMessageItem) {
            let is_saved = self.saved_ids.with_untracked(|s| s.contains(&updated.id));
            for sig in [self.saved_items, self.later_items, self.mentions_list, self.threads_list] {
                update_vec_item(sig, |m| m.id == updated.id, |slot| Self::merge_updated_into_slot(slot, updated, is_saved));
            }
            if updated.pinned {
                self.pinned_items.update(|pinned| {
                    if let Some(slot) = pinned.iter_mut().find(|m| m.id == updated.id) {
                        Self::merge_updated_into_slot(slot, updated, is_saved);
                    } else {
                        let mut merged = updated.clone();
                        merged.saved = updated.saved || is_saved;
                        pinned.insert(0, merged);
                    }
                });
            } else {
                retain_vec_if(self.pinned_items, |m| m.id != updated.id);
                if self.pinned_meta.with_untracked(|m| m.contains_key(&updated.id)) {
                    self.pinned_meta.update(|m| { m.remove(&updated.id); });
                }
                if matches!(self.overlay.get_untracked(), Some(ActiveOverlay::PinnedActionSheet(id)) if id == updated.id) {
                    self.overlay.set(None);
                }
            }
        }
        fn remove_message_from_secondary_lists(self, message_id: Uuid) {
            let removed_mention_ids: Vec<Uuid> = self.mentions_list.with_untracked(|list| {
                list.iter()
                    .filter(|m| m.id == message_id || m.parent_id == Some(message_id))
                    .map(|m| m.id)
                    .collect()
            });
            let removed_later_ids: Vec<Uuid> = self.later_items.with_untracked(|list| {
                list.iter()
                    .filter(|m| m.id == message_id || m.parent_id == Some(message_id))
                    .map(|m| m.id)
                    .collect()
            });
            let removed_saved_ids: Vec<Uuid> = self.saved_items.with_untracked(|list| {
                list.iter()
                    .filter(|m| m.id == message_id || m.parent_id == Some(message_id))
                    .map(|m| m.id)
                    .collect()
            });
            let removed_pinned_ids: Vec<Uuid> = self.pinned_items.with_untracked(|list| {
                list.iter()
                    .filter(|m| m.id == message_id || m.parent_id == Some(message_id))
                    .map(|m| m.id)
                    .collect()
            });
            for sig in [self.saved_items, self.pinned_items, self.later_items, self.mentions_list, self.threads_list, self.search_results] {
                retain_vec_if(sig, |m| m.id != message_id && m.parent_id != Some(message_id));
            }
            if !removed_mention_ids.is_empty() && self.mentions_meta.with_untracked(|m| removed_mention_ids.iter().any(|id| m.contains_key(id))) {
                self.mentions_meta.update(|m| { for id in &removed_mention_ids { m.remove(id); } });
            }
            if !removed_later_ids.is_empty() && self.later_meta.with_untracked(|m| removed_later_ids.iter().any(|id| m.contains_key(id))) {
                self.later_meta.update(|m| { for id in &removed_later_ids { m.remove(id); } });
            }
            if !removed_saved_ids.is_empty() && self.saved_meta.with_untracked(|m| removed_saved_ids.iter().any(|id| m.contains_key(id))) {
                self.saved_meta.update(|m| { for id in &removed_saved_ids { m.remove(id); } });
            }
            if !removed_pinned_ids.is_empty() && self.pinned_meta.with_untracked(|m| removed_pinned_ids.iter().any(|id| m.contains_key(id))) {
                self.pinned_meta.update(|m| { for id in &removed_pinned_ids { m.remove(id); } });
            }
            if self.threads_meta.with_untracked(|m| m.contains_key(&message_id)) {
                self.threads_meta.update(|m| { m.remove(&message_id); });
            }
            if self.followed_thread_ids.with_untracked(|s| s.contains(&message_id)) {
                self.followed_thread_ids.update(|s| { s.remove(&message_id); });
            }
            if self.thread_unread_counts.with_untracked(|m| m.contains_key(&message_id)) {
                self.thread_unread_counts.update(|m| { m.remove(&message_id); });
            }
            for sig in [self.saved_ids, self.later_ids] {
                if sig.with_untracked(|s| {
                    s.contains(&message_id)
                        || removed_later_ids.iter().any(|id| s.contains(id))
                        || removed_saved_ids.iter().any(|id| s.contains(id))
                }) {
                    sig.update(|s| {
                        s.remove(&message_id);
                        for id in &removed_later_ids { s.remove(id); }
                        for id in &removed_saved_ids { s.remove(id); }
                    });
                }
            }
        }
        fn remove_deleted_message_local(
            self,
            channel_hint: Option<Uuid>,
            message_id: Uuid,
            parent_override: Option<Uuid>,
            parent_reply_count: Option<i64>,
            close_deleted_overlays: bool,
            persist_tombstone: bool,
        ) -> (Option<Uuid>, Vec<Uuid>) {
            let (removed_ids, deleted_keys, existing_meta, deleted_msg_snap, mut deleted_att_file_ids) = self.messages.with_untracked(|all| {
                let (mut ids, mut keys, mut meta, mut snap, mut fids) = (HashSet::from([message_id]), vec![message_id], None, None, HashSet::new());
                for m in all {
                    if m.id == message_id {
                        meta = Some((m.channel_id, m.pinned, m.parent_id));
                        snap = Some((m.channel_id, m.seq, m.parent_id, m.sender_id, m.is_webhook));
                        if let Some(ck) = m.client_key { keys.push(ck); }
                        for a in &m.attachments { fids.insert(a.id); }
                    } else if m.parent_id == Some(message_id) {
                        ids.insert(m.id);
                        keys.push(m.id);
                        if let Some(ck) = m.client_key { keys.push(ck); }
                        for a in &m.attachments { fids.insert(a.id); }
                    }
                }
                (ids, keys, meta, snap, fids)
            });
            let eff_cid = channel_hint
                .filter(|id| !id.is_nil())
                .or_else(|| existing_meta.map(|(cid, _, _)| cid))
                .or_else(|| {
                    self.mentions_list.with_untracked(|list| {
                        list.iter()
                            .find(|m| m.id == message_id)
                            .map(|m| m.channel_id)
                    })
                });
            let deleted_unread_mentions: u32 = self.mentions_list.with_untracked(|list| {
                list.iter()
                    .filter(|m| {
                        (m.id == message_id || m.parent_id == Some(message_id))
                            && self.mention_is_unread(m)
                    })
                    .count() as u32
            });
            let eff_parent_pre = parent_override.or_else(|| existing_meta.and_then(|(_, _, p)| p));
            let me_uid = self.current_user_id.get_untracked();
            let deleted_from_other = deleted_msg_snap
                .is_some_and(|(_, _, _, sid, wh)| wh || me_uid.is_none_or(|me| sid != Some(me)));
            let ch_read_floor = eff_cid.map_or(0, |cid| {
                self.channels.with_untracked(|chs| {
                    chs.iter()
                        .find(|c| c.id == cid)
                        .map_or(0, |c| c.last_read_seq.max(c.cleared_before_seq))
                })
            });
            let deleted_unread_root = deleted_msg_snap.is_some_and(|(_, seq, par, _, _)| {
                par.is_none() && deleted_from_other && seq > ch_read_floor
            });
            let deleted_unread_reply_seq = deleted_msg_snap.and_then(|(_, seq, par, _, _)| {
                (par.is_some() && deleted_from_other && seq > 0).then_some(seq)
            });
            self.recently_deleted_message_ids.with(|d| {
                for &id in &deleted_keys {
                    if !id.is_nil() { d.insert(id); }
                }
            });
            if persist_tombstone && !self.local_demo_active.get_untracked() {
                crate::local_cache::delete_cached_message(message_id);
            }
            self.pin_sync.with(|map| {
                for id in &removed_ids {
                    map.remove(id);
                }
            });
            self.ws_pin_state_seq.with(|map| {
                for id in &removed_ids {
                    map.remove(id);
                }
            });
            if self.inline_editing_message_id.get_untracked().is_some_and(|id| removed_ids.contains(&id)) { self.cancel_inline_edit(); }
            if self.editing_message_id.get_untracked().is_some_and(|id| removed_ids.contains(&id)) { self.cancel_editing_in_composer(); }
            if self.thread_editing_message_id.get_untracked().is_some_and(|id| removed_ids.contains(&id)) { self.cancel_thread_editing(); }
            if self.reply_targets.with_untracked(|m| m.values().any(|q| removed_ids.contains(&q.message_id))) {
                self.reply_targets.update(|m| m.retain(|_, q| !removed_ids.contains(&q.message_id)));
            }
            if self.active_thread_root_id.get_untracked() == Some(message_id) {
                self.discard_composer_attachments_and_uploads(ComposerScope::Thread);
                self.active_thread_root_id.set(None);
                if self.right_panel.get_untracked() == RightPanel::Thread { self.right_panel.set(RightPanel::None); }
            }
            self.discard_stashed_thread_attachments_for_roots(&removed_ids);
            if close_deleted_overlays {
                for sig in [self.context_menu_message_id, self.hovered_message_id] {
                    if sig.get_untracked().is_some_and(|id| removed_ids.contains(&id)) { sig.set(None); self.hover_menu_open.set(false); }
                }
                if self.overlay.with_untracked(|ov| match ov {
                    Some(ActiveOverlay::MessageActionSheet(id) | ActiveOverlay::MentionActionSheet(id) | ActiveOverlay::LaterActionSheet(id) | ActiveOverlay::SavedActionSheet(id) | ActiveOverlay::PinnedActionSheet(id) | ActiveOverlay::ThreadActionSheet(id) | ActiveOverlay::ConfirmDeleteMessage(id)) => removed_ids.contains(id),
                    Some(ActiveOverlay::EmojiPicker) => self.emoji_target_message_id.get_untracked().is_some_and(|id| removed_ids.contains(&id)),
                    _ => false,
                }) { self.overlay.set(None); }
                if self.emoji_target_message_id.get_untracked().is_some_and(|id| removed_ids.contains(&id)) {
                    self.emoji_target_message_id.set(None);
                    self.reaction_picker_anchor.set(ReactionPickerAnchor::None);
                }
            }
            if self.multi_select_ids.with_untracked(|sel| removed_ids.iter().any(|id| sel.contains(id))) {
                self.multi_select_ids.update(|sel| sel.retain(|id| !removed_ids.contains(id)));
            }
            let was_pinned_ch = existing_meta.and_then(|(cid, pinned, _)| pinned.then_some(cid))
                .or_else(|| self.pinned_items.with_untracked(|p| p.iter().find(|m| m.id == message_id).map(|m| m.channel_id)));
            let eff_parent = parent_override.or_else(|| existing_meta.and_then(|(_, _, p)| p));
            let existed = existing_meta.is_some();
            let mut computed_next = None;
            if existed || removed_ids.len() > 1 || eff_parent.is_some() {
                self.messages.update(|all| {
                    all.retain(|m| m.id != message_id && m.parent_id != Some(message_id));
                    if let Some(pid) = eff_parent {
                        let next_opt = parent_reply_count.map(|c| c.max(0) as u32).or_else(|| {
                            existed.then(|| {
                                all.iter().find(|m| m.id == pid).map(|r| r.reply_count.saturating_sub(1))
                                    .unwrap_or_else(|| self.threads_list.with_untracked(|tl| tl.iter().find(|r| r.id == pid).map_or(0, |r| r.reply_count.saturating_sub(1))))
                            })
                        });
                        if let Some(cnt) = next_opt {
                            computed_next = Some((pid, cnt));
                            if let Some(root) = all.iter_mut().find(|m| m.id == pid) { root.reply_count = cnt; }
                        }
                    }
                });
            }
            if let Some((pid, cnt)) = computed_next {
                if cnt == 0 { retain_vec_if(self.threads_list, |m| m.id != pid); }
                else { update_vec_item(self.threads_list, |m| m.id == pid, |root| root.reply_count = cnt); }
            }
            self.remove_message_from_secondary_lists(message_id);
            if self.workspace_files.with_untracked(|fs| {
                fs.iter().any(|f| {
                    f.message_id.is_some_and(|id| removed_ids.contains(&id))
                        || f.parent_id.is_some_and(|id| removed_ids.contains(&id))
                })
            }) {
                let me_uid = self.effective_current_user_id_untracked();
                let mut removed_file_ids = HashSet::new();
                self.workspace_files.update(|fs| {
                    fs.retain_mut(|f| {
                        let affected = f.message_id.is_some_and(|id| removed_ids.contains(&id))
                            || f.parent_id.is_some_and(|id| removed_ids.contains(&id));
                        if !affected {
                            return true;
                        }
                        if me_uid.is_some() && f.uploader_id == me_uid {
                            f.message_id = None;
                            f.parent_id = None;
                            f.channel_id = None;
                            f.channel_kind = None;
                            f.channel_name.clear();
                            true
                        } else {
                            removed_file_ids.insert(f.id);
                            false
                        }
                    });
                });
                if !removed_file_ids.is_empty()
                    && close_deleted_overlays
                    && self.overlay.with_untracked(|ov| match ov {
                        Some(
                            ActiveOverlay::FileActionSheet(fid)
                            | ActiveOverlay::ConfirmDeleteFile { file_id: fid, .. },
                        ) => removed_file_ids.contains(fid),
                        _ => false,
                    })
                {
                    self.overlay.set(None);
                }
                deleted_att_file_ids.extend(removed_file_ids);
            }
            if !deleted_att_file_ids.is_empty() {
                crate::live_api_ext::evict_cached_media_for_file_ids(
                    deleted_att_file_ids.into_iter().collect(),
                );
            }
            let prune_meta_keys: HashSet<Uuid> = deleted_keys.iter().copied().collect();
            self.prune_message_metadata_maps(&prune_meta_keys);
            if let Some((del_cid, del_seq, None, _, _)) = deleted_msg_snap
                && del_seq > 0
            {
                let mut cleared_preview = false;
                update_vec_item(self.channels, |c| c.id == del_cid, |ch| {
                    if ch
                        .last_message_preview
                        .as_ref()
                        .is_some_and(|p| p.seq == del_seq)
                    {
                        ch.last_message_preview = None;
                        cleared_preview = true;
                    }
                });
                let cur_ws = self.active_workspace_id.get_untracked();
                scrub_channel_preview_in_persistent_snapshots(
                    del_cid,
                    None,
                    Some(del_seq),
                    (!cur_ws.is_nil()).then_some(cur_ws),
                );
                if cleared_preview {
                    self.persist_boot_snapshot();
                }
            }
            if let Some(cid) = was_pinned_ch {
                update_vec_item(self.channels, |c| c.id == cid, |ch| ch.pinned_count = ch.pinned_count.saturating_sub(1));
            }
            // Reconcile channel, scroll-below, and thread unread counts when an unread
            // message/reply is deleted so ghost unread badges never remain.
            if let Some(cid) = eff_cid {
                if deleted_unread_root || deleted_unread_mentions > 0 {
                    update_vec_item(self.channels, |c| c.id == cid, |ch| {
                        if deleted_unread_root {
                            ch.unread_count = ch.unread_count.saturating_sub(1);
                        }
                        if deleted_unread_mentions > 0 {
                            ch.mention_count = ch.mention_count.saturating_sub(deleted_unread_mentions);
                        }
                    });
                } else if eff_parent_pre.is_none()
                    && self
                        .external_channel_unread_counts
                        .with_untracked(|ext| {
                            ext.get(&cid)
                                .is_some_and(|e| e.recent_ids.contains(&message_id))
                        })
                {
                    self.external_channel_unread_counts.update(|ext| {
                        if let Some(entry) = ext.get_mut(&cid) {
                            if let Some(pos) =
                                entry.recent_ids.iter().position(|id| *id == message_id)
                            {
                                entry.recent_ids.remove(pos);
                                entry.count = entry.count.saturating_sub(1);
                            }
                            if entry.count == 0 {
                                ext.remove(&cid);
                            }
                        }
                    });
                }
                if self.active_channel_id.get_untracked() == cid {
                    if deleted_unread_root && self.unread_below_count.get_untracked() > 0 {
                        self.unread_below_count.set(
                            self.unread_below_count.get_untracked().saturating_sub(1),
                        );
                    }
                    if self.first_unread_message_id.get_untracked() == Some(message_id) {
                        let next_first = self.messages.with_untracked(|all| {
                            all.iter()
                                .filter(|m| {
                                    m.channel_id == cid
                                        && m.parent_id.is_none()
                                        && m.seq > ch_read_floor
                                        && (m.is_webhook
                                            || me_uid.is_none_or(|me| m.sender_id != Some(me)))
                                })
                                .min_by_key(|m| m.seq)
                                .map(|m| m.id)
                        });
                        self.first_unread_message_id.set(next_first);
                    }
                }
                if !existed && self.is_live_connected_untracked() {
                    let has_ch_unreads = self.channels.with_untracked(|chs| {
                        chs.iter()
                            .find(|c| c.id == cid)
                            .is_some_and(|c| c.unread_count > 0 || c.mention_count > 0)
                    });
                    if has_ch_unreads {
                        crate::live_api_ext::schedule_coalesced_channel_counts_refresh(
                            self,
                            self.active_workspace_id.get_untracked(),
                        );
                    }
                }
            }
            if let Some(pid) = eff_parent_pre {
                let had_thread_unread = self
                    .thread_unread_counts
                    .with_untracked(|m| m.get(&pid).copied().unwrap_or(0));
                let thread_floor = self
                    .thread_read_sync
                    .with(|sync| sync.get(&pid).map_or(0, |st| st.confirmed_seq))
                    .max(ch_read_floor);
                let deleted_unread_reply =
                    deleted_unread_reply_seq.is_some_and(|r_seq| r_seq > thread_floor);
                if parent_reply_count == Some(0) {
                    if had_thread_unread > 0 {
                        self.thread_unread_counts.update(|m| {
                            m.remove(&pid);
                        });
                    }
                } else if had_thread_unread > 0 {
                    if deleted_unread_reply {
                        self.thread_unread_counts.update(|m| {
                            if let Some(cnt) = m.get_mut(&pid) {
                                *cnt = cnt.saturating_sub(1);
                                if *cnt == 0 {
                                    m.remove(&pid);
                                }
                            }
                        });
                    } else if deleted_unread_reply_seq.is_none()
                        && !existed
                        && self.is_live_connected_untracked()
                    {
                        crate::live_api::fetch_threads(self);
                    }
                }
                if deleted_unread_reply
                    && self.active_thread_root_id.get_untracked() == Some(pid)
                    && self.thread_unread_below_count.get_untracked() > 0
                {
                    self.thread_unread_below_count.set(
                        self.thread_unread_below_count.get_untracked().saturating_sub(1),
                    );
                }
            }
            (existing_meta.map(|(cid, _, _)| cid), deleted_keys)
        }
        pub(crate) fn is_channel_live_and_unpurged(self, channel_id: Uuid, req_seq: u64) -> bool {
            !channel_id.is_nil()
                && self.channels.with_untracked(|chs| chs.iter().any(|c| c.id == channel_id))
                && self.channel_purge_seq.with(|m| m.get(&channel_id).copied().unwrap_or(0) <= req_seq)
        }
        pub(crate) fn can_enqueue_retryable_send(self, ws_id: Uuid, channel_id: Uuid, req_seq: u64) -> bool {
            !channel_id.is_nil()
                && self.channel_purge_seq.with(|m| m.get(&channel_id).copied().unwrap_or(0) <= req_seq)
                && (ws_id.is_nil()
                    || self.workspace_revoke_seq.with(|m| m.get(&ws_id).copied().unwrap_or(0) <= req_seq))
        }
        pub(crate) fn begin_pending_outbox_grace(self, stable_key: Uuid) {
            if stable_key.is_nil() {
                return;
            }
            self.pending_outbox_grace_ids.update(|s| {
                s.insert(stable_key);
            });
            spawn_delayed(800, move || {
                self.end_pending_outbox_grace(stable_key);
            });
        }
        pub(crate) fn end_pending_outbox_grace(self, stable_key: Uuid) {
            if stable_key.is_nil() {
                return;
            }
            if self.pending_outbox_grace_ids.with_untracked(|s| s.contains(&stable_key)) {
                self.pending_outbox_grace_ids.update(|s| {
                    s.remove(&stable_key);
                });
            }
        }
        pub(crate) fn monotonic_optimistic_now(self, channel_id: Uuid) -> DateTime<Utc> {
            let now = Utc::now();
            let (max_pending, max_confirmed) = self.messages.with_untracked(|all| {
                let mut mp: Option<DateTime<Utc>> = None;
                let mut mc: Option<DateTime<Utc>> = None;
                for m in all.iter().filter(|m| m.channel_id == channel_id) {
                    if m.pending_outbox {
                        mp = Some(mp.map_or(m.created_at, |p| p.max(m.created_at)));
                    } else {
                        mc = Some(mc.map_or(m.created_at, |p| p.max(m.created_at)));
                    }
                }
                (mp, mc)
            });
            let mut floor = now;
            // Absorb minor client-behind-server clock skew (<= 10m) so newly sent messages never
            // render with an earlier timestamp or date divider than the confirmed row above them.
            if let Some(prev_c) = max_confirmed
                && prev_c >= floor
                && (prev_c - floor) <= chrono::Duration::minutes(10)
            {
                floor = prev_c + chrono::Duration::milliseconds(1);
            }
            if let Some(prev_p) = max_pending
                && floor <= prev_p
            {
                floor = prev_p + chrono::Duration::milliseconds(1);
            }
            floor
        }
        pub(crate) fn reconcile_confirmed_message(
            self,
            client_msg_id: Uuid,
            mut confirmed: ChatMessageItem,
            parent_reply_count: Option<i64>,
        ) {
            let (parent, confirmed_id) = (confirmed.parent_id, confirmed.id);
            if self.recently_deleted_message_ids.with(|d| {
                d.contains(&confirmed_id)
                    || (!client_msg_id.is_nil() && d.contains(&client_msg_id))
                    || parent.is_some_and(|p| d.contains(&p))
            }) {
                return;
            }
            let matches_target = |m: &ChatMessageItem| {
                m.id == confirmed_id
                    || (!client_msg_id.is_nil()
                        && (m.id == client_msg_id || m.client_key == Some(client_msg_id)))
            };
            let merge_from_prev = |prev: &ChatMessageItem, next: &mut ChatMessageItem| {
                next.client_key = prev.client_key.or_else(|| {
                    (!client_msg_id.is_nil() && prev.id == client_msg_id).then_some(client_msg_id)
                });
                next.saved = prev.saved || next.saved;
                if next.reply_to.is_none() {
                    next.reply_to = prev.reply_to.clone();
                }
                if next.sender_title.is_none() {
                    next.sender_title = prev.sender_title.clone();
                }
                if next.sender_avatar_url.is_none() {
                    next.sender_avatar_url = prev.sender_avatar_url.clone();
                }
                if !prev.pending_outbox {
                    if prev.edited && !next.edited {
                        next.body = prev.body.clone();
                        next.edited = true;
                        next.edited_at = prev.edited_at;
                    } else if next.edited && next.edited_at.is_none() {
                        next.edited_at = prev.edited_at;
                    }
                    next.pinned = prev.pinned || next.pinned;
                    next.reply_count = next.reply_count.max(prev.reply_count);
                    if next.reactions.is_empty() && !prev.reactions.is_empty() {
                        next.reactions = prev.reactions.clone();
                    }
                }
                for rx in &mut next.reactions {
                    if let Some(p) = prev.reactions.iter().find(|p| p.emoji == rx.emoji) {
                        rx.mine = rx.mine || p.mine;
                    }
                }
            };
            let needs_change = self.messages.with_untracked(|all| {
                let mut matched_count = 0usize;
                let mut first_prev: Option<&ChatMessageItem> = None;
                for m in all {
                    if matches_target(m) {
                        if first_prev.is_none() {
                            first_prev = Some(m);
                        }
                        matched_count += 1;
                    }
                }
                if matched_count != 1 {
                    return true;
                }
                let parent_differs = parent.is_some_and(|pid| {
                    all.iter().find(|m| m.id == pid).is_some_and(|root| {
                        parent_reply_count.is_some_and(|c| root.reply_count != c.max(0) as u32)
                    })
                });
                if parent_differs {
                    return true;
                }
                let Some(prev) = first_prev else {
                    return true;
                };
                let mut candidate = confirmed.clone();
                merge_from_prev(prev, &mut candidate);
                prev != &candidate
            });
            let server_id = confirmed.id;
            self.end_pending_outbox_grace(client_msg_id);
            self.end_pending_outbox_grace(server_id);
            if !needs_change {
                self.remap_optimistic_message_refs(client_msg_id, server_id);
                return;
            }
            let confirmed_ch = confirmed.channel_id;
            self.messages.update(|all| {
                let matched_idx = all.iter().position(&matches_target);
                if let Some(idx) = matched_idx {
                    let prev = &all[idx];
                    merge_from_prev(prev, &mut confirmed);
                    let has_dup = all
                        .iter()
                        .enumerate()
                        .any(|(i, m)| i != idx && matches_target(m));
                    if !has_dup {
                        let new_key = msg_sort_key(&confirmed);
                        let prev_ok = idx == 0 || msg_sort_key(&all[idx - 1]) <= new_key;
                        let next_ok = idx + 1 >= all.len() || new_key <= msg_sort_key(&all[idx + 1]);
                        if prev_ok && next_ok {
                            all[idx] = confirmed;
                            if let Some(pid) = parent
                                && let Some(root) = all.iter_mut().find(|m| m.id == pid)
                                && let Some(cnt) = parent_reply_count
                            {
                                root.reply_count = cnt.max(0) as u32;
                            }
                            return;
                        }
                    }
                }
                all.retain(|m| !matches_target(m));
                if let Some(pid) = parent
                    && let Some(root) = all.iter_mut().find(|m| m.id == pid)
                {
                    if let Some(cnt) = parent_reply_count {
                        root.reply_count = cnt.max(0) as u32;
                    } else if matched_idx.is_none() {
                        root.reply_count = root.reply_count.saturating_add(1);
                    }
                }
                insert_message_sorted(all, confirmed);
            });
            // Enforce per-channel RAM cap on inbound inserts (L6) including active-thread replies.
            self.enforce_channel_ram_cap(confirmed_ch);
            self.remap_optimistic_message_refs(client_msg_id, server_id);
        }
        pub(crate) fn is_channel_cached_in_ram(self, channel_id: Uuid) -> bool {
            if self.active_channel_id.get_untracked() == channel_id
                || self.recent_channel_lru.with(|lru| lru.contains(&channel_id))
            {
                return true;
            }
            !self.live_mode.get_untracked()
                && self.messages.with_untracked(|ms| {
                    ms.iter().any(|m| {
                        m.channel_id == channel_id && m.parent_id.is_none() && !m.pending_outbox
                    })
                })
        }
        pub(crate) fn upsert_pending_outbox_message(self, msg: ChatMessageItem) {
            let mid = msg.id;
            let ck = msg.client_key;
            self.end_pending_outbox_grace(mid);
            if let Some(c) = ck {
                self.end_pending_outbox_grace(c);
            }
            self.messages.update(|all| {
                all.retain(|m| {
                    m.id != mid && ck.is_none_or(|c| m.id != c && m.client_key != Some(c))
                });
                insert_message_sorted(all, msg);
            });
        }
        pub(crate) fn update_channel_preview_for_own_message(self, msg: &ChatMessageItem) {
            if msg.parent_id.is_some() || msg.channel_id.is_nil() {
                return;
            }
            let cid = msg.channel_id;
            let next_att_kind = Self::channel_attachment_kind(&msg.attachments);
            let next_att_cnt = msg.attachments.len() as u32;
            update_vec_item(self.channels, |c| c.id == cid, |ch| {
                let is_newer = if msg.pending_outbox {
                    ch.last_message_at.is_none_or(|t| msg.created_at >= t)
                } else {
                    msg.seq >= ch.last_seq
                        || ch.last_message_at.is_none_or(|t| msg.created_at >= t)
                };
                if !msg.pending_outbox {
                    ch.last_seq = ch.last_seq.max(msg.seq);
                }
                if is_newer {
                    ch.last_message_at = Some(msg.created_at);
                    ch.last_message_preview = Some(ChannelLastMessagePreviewItem {
                        seq: if msg.pending_outbox { ch.last_seq } else { msg.seq },
                        sender_id: msg.sender_id,
                        sender_name: msg.sender_name.clone(),
                        text: msg.body.clone(),
                        attachment_kind: next_att_kind.clone(),
                        attachment_count: next_att_cnt,
                    });
                }
            });
        }
        fn remap_optimistic_message_refs(self, client_msg_id: Uuid, server_id: Uuid) {
            if client_msg_id.is_nil() || client_msg_id == server_id {
                return;
            }
            let cid = client_msg_id;
            let remap_opt = |sig: Signal<Option<Uuid>>| {
                if sig.get_untracked() == Some(cid) {
                    sig.set(Some(server_id));
                }
            };
            remap_opt(self.context_menu_message_id);
            remap_opt(self.emoji_target_message_id);
            remap_opt(self.editing_message_id);
            remap_opt(self.inline_editing_message_id);
            remap_opt(self.thread_editing_message_id);
            remap_opt(self.highlighted_message_id);
            remap_opt(self.active_thread_root_id);
            let remap_set = |sig: Signal<HashSet<Uuid>>| {
                if sig.with_untracked(|s| s.contains(&cid)) {
                    sig.update(|s| {
                        if s.remove(&cid) {
                            s.insert(server_id);
                        }
                    });
                }
            };
            remap_set(self.multi_select_ids);
            remap_set(self.saved_ids);
            remap_set(self.later_ids);
            // Mirror custom /meet MeetingCardDto across both optimistic client_msg_id and server_id
            // so confirmed messages never flicker or lose their meeting card regardless of stable_key().
            let card_opt = self.meeting_cards.with_untracked(|m| {
                m.get(&server_id)
                    .cloned()
                    .or_else(|| m.get(&cid).cloned())
            });
            if let Some(card) = card_opt {
                self.meeting_cards.update(|m| {
                    m.entry(cid).or_insert_with(|| card.clone());
                    m.entry(server_id).or_insert(card);
                });
            }
            let nb_card_opt = self.notebook_cards.with_untracked(|m| {
                m.get(&server_id)
                    .cloned()
                    .or_else(|| m.get(&cid).cloned())
            });
            if let Some(card) = nb_card_opt {
                self.notebook_cards.update(|m| {
                    m.entry(cid).or_insert_with(|| card.clone());
                    m.entry(server_id).or_insert(card);
                });
            }
            match self.overlay.get_untracked() {
                Some(ActiveOverlay::MessageActionSheet(id)) if id == cid => {
                    self.overlay.set(Some(ActiveOverlay::MessageActionSheet(server_id)));
                }
                Some(ActiveOverlay::ConfirmDeleteMessage(id)) if id == cid => {
                    self.overlay.set(Some(ActiveOverlay::ConfirmDeleteMessage(server_id)));
                }
                _ => {}
            }
        }
        fn ws_on_msg_created(self, locale: Locale, channel_id: Uuid, message: MessageDto, direct_mentions: Vec<Uuid>, parent_reply_count: Option<i64>) {
            let mentions_only = self.notify_scope.get_untracked() != "all";
            let (mut ch_notify_level, mut ch_name, mut ch_is_dm, mut ch_is_group_dm) = self
                .channel_notify_levels
                .with(|m| m.get(&channel_id).cloned())
                .map_or_else(
                    || {
                        (
                            effective_channel_notify_level(None, false, mentions_only),
                            String::new(),
                            false,
                            false,
                        )
                    },
                    |(lv, is_dm)| {
                        (
                            effective_channel_notify_level(Some(lv.as_str()), is_dm, mentions_only),
                            String::new(),
                            is_dm,
                            false,
                        )
                    },
                );
            let (mut found_ch, mut cleared_before, mut ch_last_seq, mut ch_last_msg_at) =
                (false, 0_i64, 0_i64, None);
            self.channels.with_untracked(|chs| {
                if let Some(ch) = chs.iter().find(|c| c.id == channel_id) {
                    found_ch = true;
                    cleared_before = ch.cleared_before_seq;
                    ch_name = ch.name.clone();
                    ch_is_dm = ch.is_direct();
                    ch_is_group_dm = ch.is_group_direct();
                    ch_last_seq = ch.last_seq;
                    ch_last_msg_at = ch.last_message_at;
                    ch_notify_level = effective_channel_notify_level(
                        Some(ch.notify_level.as_str()),
                        ch_is_dm,
                        mentions_only,
                    );
                }
            });
            // Drop stale/queued WS frames at or below the user's cleared watermark BEFORE
            // reconciling into RAM or triggering attachment prefetch.
            if found_ch && cleared_before > 0 && message.seq <= cleared_before {
                return;
            }
            let (client_id, parent) = (message.client_msg_id, message.parent_id);
            let msg = live_api::message_from_dto(&message, locale);
            let is_active_ch = msg.channel_id == self.active_channel_id.get_untracked();
            let is_open_reply = parent.is_some() && self.active_thread_root_id.get_untracked() == parent;
            let in_archive_gap = parent.is_none()
                && self.channel_has_newer_gap.get_untracked() == Some(msg.channel_id);
            let keep_in_ram = !in_archive_gap
                && (is_active_ch || is_open_reply || self.recent_channel_lru.with(|lru| lru.contains(&msg.channel_id)));
            let cur_uid = self.current_user_id.get_untracked();
            let is_mine = !message.webhook && cur_uid.is_some() && msg.sender_id == cur_uid;
            let is_mention = cur_uid.is_some_and(|uid| direct_mentions.contains(&uid) || message.mentions.contains(&uid));
            let store_msg_meta = found_ch && (keep_in_ram || is_mention);
            let mut meeting_title: Option<String> = None;
            if let Some(meeting_val) = message.body.get("meeting")
                && let Ok(card) =
                    serde_json::from_value::<oarchat_protocol::models::MeetingCardDto>(meeting_val.clone())
            {
                if !card.title.trim().is_empty() {
                    meeting_title = Some(card.title.clone());
                }
                if store_msg_meta {
                    let mkey = msg.stable_key();
                    let mid = msg.id;
                    self.meeting_cards.update(|m| {
                        m.insert(mkey, card.clone());
                        m.insert(mid, card.clone());
                        if !client_id.is_nil() {
                            m.insert(client_id, card);
                        }
                    });
                }
            }
            if store_msg_meta
                && let Some(nb_val) = message.body.get("notebook_card")
                && let Ok(card) =
                    serde_json::from_value::<oarchat_protocol::notebook::NotebookCardDto>(nb_val.clone())
            {
                let mkey = msg.stable_key();
                let mid = msg.id;
                self.notebook_cards.update(|m| {
                    m.insert(mkey, card.clone());
                    m.insert(mid, card.clone());
                    if !client_id.is_nil() {
                        m.insert(client_id, card);
                    }
                });
            }
            if store_msg_meta
                && let Some(card) = crate::live_api::extract_structured_card_from_body(&message.body)
            {
                let mkey = msg.stable_key();
                let mid = msg.id;
                self.structured_cards.update(|m| {
                    m.insert(mkey, card.clone());
                    m.insert(mid, card.clone());
                    if !client_id.is_nil() {
                        m.insert(client_id, card);
                    }
                });
            }
            if store_msg_meta
                && let Some(an_val) = message.body.get("analytics_card")
                && let Ok(card) =
                    serde_json::from_value::<oarchat_protocol::AnalyticsCardDto>(an_val.clone())
            {
                let effective = if self.is_workspace_guest_untracked() {
                    oarchat_protocol::AnalyticsCardDto::redacted_placeholder()
                } else {
                    card
                };
                let mkey = msg.stable_key();
                let mid = msg.id;
                self.analytics_cards.update(|m| {
                    m.insert(mkey, effective.clone());
                    m.insert(mid, effective.clone());
                    if !client_id.is_nil() {
                        m.insert(client_id, effective);
                    }
                });
            }
            if found_ch
                && let Some(mon_val) = message.body.get("monitor_card")
                && let Ok(card) =
                    serde_json::from_value::<oarchat_protocol::MonitorCardDto>(mon_val.clone())
            {
                let effective = if self.is_workspace_guest_untracked() {
                    oarchat_protocol::MonitorCardDto::redacted_placeholder()
                } else {
                    card
                };
                let is_live_alert = !effective.redacted && effective.card_kind == "alert";
                if store_msg_meta {
                    let mkey = msg.stable_key();
                    let mid = msg.id;
                    self.monitor_cards.update(|m| {
                        m.insert(mkey, effective.clone());
                        m.insert(mid, effective.clone());
                        if !client_id.is_nil() {
                            m.insert(client_id, effective);
                        }
                    });
                }
                if is_live_alert {
                    self.monitor.last_synced_ms.set(0);
                    if self.live_mode.get_untracked()
                        && !self.is_workspace_guest_untracked()
                        && ((self.rail_view.get_untracked() == RailView::Apps
                            && self.active_workspace_app.get_untracked()
                                == Some(WorkspaceAppId::Beacon))
                            || self.monitor.mobile_node_open.get_untracked())
                        && !self.monitor.loading.get_untracked()
                    {
                        crate::monitor_api::hydrate_monitor(self, true);
                    }
                }
            }
            if found_ch
                && store_msg_meta
                && let Some(iss_val) = message.body.get("issue_card")
                && let Ok(card) =
                    serde_json::from_value::<oarchat_protocol::IssueCardDto>(iss_val.clone())
            {
                let effective = if self.is_workspace_guest_untracked()
                    && card.is_restricted_for_guest()
                {
                    oarchat_protocol::IssueCardDto::redacted_placeholder()
                } else {
                    card
                };
                let mkey = msg.stable_key();
                let mid = msg.id;
                self.issue_cards.update(|m| {
                    m.insert(mkey, effective.clone());
                    m.insert(mid, effective.clone());
                    if !client_id.is_nil() {
                        m.insert(client_id, effective);
                    }
                });
            }
            if store_msg_meta
                && let Some(em_val) = message.body.get("email_meta")
                && let Ok(meta) =
                    serde_json::from_value::<oarchat_protocol::EmailMessageMetaDto>(em_val.clone())
            {
                let mkey = msg.stable_key();
                let mid = msg.id;
                self.email_metas.update(|m| {
                    m.insert(mkey, meta.clone());
                    m.insert(mid, meta.clone());
                    if !client_id.is_nil() {
                        m.insert(client_id, meta);
                    }
                });
            }
            if store_msg_meta
                && (message.body.get("internal_only").and_then(|v| v.as_bool()) == Some(true)
                    || message.body.get("only_visible_to_user_id").is_some())
            {
                let mkey = msg.stable_key();
                let mid = msg.id;
                self.internal_only_msg_ids.update(|s| {
                    s.insert(mkey);
                    s.insert(mid);
                    if !client_id.is_nil() {
                        s.insert(client_id);
                    }
                });
            }
            if store_msg_meta
                && let Some(emoji) = message.body.get("icon_emoji").and_then(|v| v.as_str()).filter(|s| !s.is_empty())
            {
                let mkey = msg.stable_key();
                let mid = msg.id;
                let em = emoji.to_string();
                self.message_icon_emojis.update(|m| {
                    m.insert(mkey, em.clone());
                    m.insert(mid, em.clone());
                    if !client_id.is_nil() {
                        m.insert(client_id, em);
                    }
                });
            }
            let mention_snap = (found_ch && is_mention && !is_mine).then(|| msg.clone());
            let reply_thread_snap = parent.map(|pid| {
                let att_kind = msg.attachments.first().map(|a| {
                    let mime = a.mime.to_ascii_lowercase();
                    if mime.starts_with("image/") { "image".to_string() }
                    else if mime.starts_with("video/") { "video".to_string() }
                    else { "file".to_string() }
                });
                (pid, msg.body.clone(), msg.sender_name.clone(), msg.sender_id, att_kind, msg.seq, msg.id, msg.created_at)
            });
            let (sender_name, sender_id, body_preview, msg_id, msg_seq, msg_created_at, atts, bot_avatar_fid) = (
                msg.sender_name.clone(),
                msg.sender_id,
                msg.body.clone(),
                msg.id,
                msg.seq,
                msg.created_at,
                msg.attachments.clone(),
                parse_avatar_file_id(msg.sender_avatar_url.as_deref()),
            );
            if keep_in_ram {
                self.reconcile_confirmed_message(client_id, msg, parent_reply_count);
                if let Some(fid) = bot_avatar_fid {
                    live_api::resolve_avatar_media_url(self, fid);
                }
                live_api::prefetch_attachments_media(self, &atts);
            }
            let next_att_kind = Self::channel_attachment_kind(&atts);
            let next_att_cnt = atts.len() as u32;
            let should_update_ch = found_ch
                && (msg_seq > ch_last_seq
                    || (!is_active_ch && !is_mine && parent.is_none())
                    || (parent.is_none()
                        && ch_last_msg_at.is_none_or(|t| msg_created_at >= t)));
            if !found_ch
                && let Some((hint_kind, hint_notify)) = self
                    .pending_granted_channel_hints
                    .with(|m| m.get(&channel_id).cloned())
            {
                ch_is_dm = hint_kind == "direct" || hint_kind == "dm";
                ch_notify_level = effective_channel_notify_level(
                    Some(hint_notify.as_str()),
                    ch_is_dm,
                    mentions_only,
                );
            }
            let app_active =
                nsh_core::prelude::lifecycle() == nsh_core::platform::Lifecycle::Active;
            // Read the store-mirrored `desktop_window_focused` signal (synced from Window v2's
            // `main_win.state()` inside the `<Window>` Owner) because `ws_on_msg_created` runs in
            // `Owner::detached()` where `desktop::window_state()` always returns `None`.
            let desktop_window_focused = self.desktop_window_focused.get_untracked();
            let viewing_active_root = is_active_ch
                && self.incoming_message_is_focused(true, None, app_active, desktop_window_focused);
            let scrolled_up_or_gap = is_active_ch
                && (self.show_scroll_to_bottom.get_untracked()
                    || self.channel_has_newer_gap.get_untracked() == Some(channel_id));
            let viewing_active_root_tail = viewing_active_root && !scrolled_up_or_gap;
            let viewing_thread_now = app_active
                && desktop_window_focused
                && !self.settings_open.get_untracked()
                && is_open_reply
                && (self.right_panel.get_untracked() == RightPanel::Thread
                    || self.rail_view.get_untracked() == RailView::Threads);
            let viewing_thread_tail =
                viewing_thread_now && !self.thread_show_scroll_to_bottom.get_untracked();
            let prev_thread_last_reply_seq = parent.map_or(0, |pid| {
                self.threads_meta
                    .with_untracked(|meta| meta.get(&pid).map_or(0, |e| e.last_reply_seq))
            });
            let is_unseen_thread_reply = parent.is_some() && msg_seq > prev_thread_last_reply_seq;
            if should_update_ch {
                update_vec_item(self.channels, |c| c.id == channel_id, |ch| {
                    let is_unseen_seq = msg_seq > ch.last_seq.max(ch.last_read_seq);
                    let is_newer = parent.is_none() && (msg_seq >= ch.last_seq || ch.last_message_at.is_none_or(|t| msg_created_at >= t));
                    ch.last_seq = ch.last_seq.max(msg_seq);
                    if is_newer {
                        ch.last_message_at = Some(msg_created_at);
                        ch.last_message_preview = Some(ChannelLastMessagePreviewItem {
                            seq: msg_seq,
                            sender_id,
                            sender_name: sender_name.clone(),
                            text: body_preview.clone(),
                            attachment_kind: next_att_kind.clone(),
                            attachment_count: next_att_cnt,
                        });
                    }
                    if is_unseen_seq && !viewing_active_root_tail && !is_mine && parent.is_none() {
                        ch.unread_count = ch.unread_count.saturating_add(1);
                        if is_mention { ch.mention_count = ch.mention_count.saturating_add(1); }
                    } else if parent.is_some()
                        && is_mention
                        && !is_mine
                        && !viewing_thread_tail
                        && is_unseen_thread_reply
                        && msg_seq > ch.last_read_seq
                    {
                        // Backend `CHANNEL_METRICS_COLS` includes unread thread-reply @mentions
                        // in `unread_mention_count` while keeping `unread_count` root-only.
                        ch.mention_count = ch.mention_count.saturating_add(1);
                    }
                });
            } else if !found_ch && !is_mine && parent.is_none() {
                // Incoming WS message for a channel outside the active workspace (or a
                // resurfaced hidden DM not yet fetched into `self.channels`): keep the
                // OS Dock/Taskbar badge count accurate until `apply_channels` or
                // `ChannelRead` reconciles it.
                let external_actionable = match ch_notify_level {
                    ChannelNotifyLevel::Nothing => false,
                    ChannelNotifyLevel::Mentions if !ch_is_dm => is_mention,
                    _ => true,
                };
                if external_actionable {
                    self.external_channel_unread_counts.update(|ext| {
                        let entry = ext.entry(channel_id).or_default();
                        let duplicate_id = entry.recent_ids.contains(&msg_id);
                        let stale_seq = msg_seq > 0 && msg_seq <= entry.max_seq;
                        if !duplicate_id && !stale_seq {
                            entry.count = entry.count.saturating_add(1);
                            entry.max_seq = entry.max_seq.max(msg_seq);
                            entry.recent_ids.push(msg_id);
                            if entry.recent_ids.len() > 64 {
                                let overflow = entry.recent_ids.len() - 64;
                                entry.recent_ids.drain(..overflow);
                            }
                        }
                    });
                }
            }
            if found_ch && viewing_active_root_tail && parent.is_none() && msg_seq > 0 {
                crate::live_api_ext::mark_channel_read_up_to_live(self, channel_id, Some(msg_seq));
            }
            if is_active_ch && !is_mine && parent.is_none() && self.show_scroll_to_bottom.get_untracked() {
                if self.first_unread_message_id.get_untracked().is_none() { self.first_unread_message_id.set(Some(msg_id)); }
                self.unread_below_count.set(self.unread_below_count.get_untracked().saturating_add(1));
            }
            if let Some(m_item) = mention_snap {
                let mention_unread = if parent.is_some() {
                    !viewing_thread_tail
                } else {
                    !viewing_active_root_tail
                };
                self.mentions_list.update(|list| {
                    list.retain(|x| x.id != m_item.id);
                    list.insert(0, m_item);
                    if list.len() > 100 { list.truncate(100); }
                });
                self.mentions_meta.update(|meta| {
                    meta.insert(msg_id, MentionMeta { channel_name: ch_name.clone(), unread: mention_unread });
                });
            }
            if let Some((pid, r_text, r_sender, r_sid, r_att, r_seq, r_id, r_at)) = reply_thread_snap {
                let was_following = self.is_thread_followed_untracked(pid);
                let already_in_threads = self
                    .threads_list
                    .with_untracked(|tl| tl.iter().any(|m| m.id == pid));
                let is_unseen_reply = r_seq > prev_thread_last_reply_seq;
                let should_track_thread = was_following || is_mention || already_in_threads || is_open_reply;
                if should_track_thread && (already_in_threads || is_unseen_reply) {
                    let root_opt = self.messages.with_untracked(|all| all.iter().find(|m| m.id == pid).cloned())
                        .or_else(|| self.threads_list.with_untracked(|tl| tl.iter().find(|m| m.id == pid).cloned()));
                    if let Some(mut root_m) = root_opt {
                        if let Some(cnt) = parent_reply_count {
                            root_m.reply_count = cnt.max(0) as u32;
                        } else if !self.messages.with_untracked(|all| all.iter().any(|m| m.id == pid)) {
                            root_m.reply_count = root_m.reply_count.saturating_add(1);
                        }
                        self.threads_list.update(|tl| {
                            if is_unseen_reply || !already_in_threads {
                                tl.retain(|m| m.id != pid);
                                tl.insert(0, root_m);
                            } else if let Some(slot) = tl.iter_mut().find(|m| m.id == pid) {
                                slot.reply_count = root_m.reply_count;
                            }
                        });
                    }
                }
                if should_track_thread || self.threads_meta.with_untracked(|m| m.contains_key(&pid)) {
                    self.threads_meta.update(|meta| {
                        let entry = meta.entry(pid).or_insert_with(|| ThreadSummaryMeta {
                            channel_name: ch_name.clone(),
                            last_reply_text: String::new(),
                            last_reply_sender_name: String::new(),
                            last_reply_sender_id: None,
                            last_reply_attachment_kind: None,
                            last_reply_seq: 0,
                            last_reply_id: None,
                            last_reply_at: r_at,
                            following: was_following,
                            participant_ids: Vec::new(),
                            participant_names: Vec::new(),
                        });
                        if !ch_name.is_empty() { entry.channel_name = ch_name.clone(); }
                        if r_seq >= entry.last_reply_seq {
                            entry.last_reply_text = r_text;
                            entry.last_reply_sender_name = r_sender.clone();
                            entry.last_reply_sender_id = r_sid;
                            entry.last_reply_attachment_kind = r_att;
                            entry.last_reply_seq = r_seq;
                            entry.last_reply_id = Some(r_id);
                            entry.last_reply_at = entry.last_reply_at.max(r_at);
                        }
                        if let Some(sid) = r_sid && !entry.participant_ids.contains(&sid) {
                            entry.participant_ids.push(sid);
                            entry.participant_names.push(r_sender);
                        }
                    });
                }
                if !is_mine {
                    if viewing_thread_now {
                        if self.thread_show_scroll_to_bottom.get_untracked() {
                            self.thread_unread_below_count.set(
                                self.thread_unread_below_count
                                    .get_untracked()
                                    .saturating_add(1),
                            );
                            if is_unseen_reply && should_track_thread {
                                self.thread_unread_counts.update(|counts| {
                                    let e = counts.entry(pid).or_insert(0);
                                    *e = e.saturating_add(1);
                                });
                            }
                        } else {
                            crate::live_api_ext::mark_thread_read(self, pid);
                        }
                    } else if is_unseen_reply && should_track_thread {
                        self.thread_unread_counts.update(|counts| {
                            let e = counts.entry(pid).or_insert(0);
                            *e = e.saturating_add(1);
                        });
                    }
                }
            }
            if !is_mine && self.desktop_notifications_enabled.get_untracked() {
                let focused = self.incoming_message_is_focused(
                    is_active_ch,
                    parent,
                    app_active,
                    desktop_window_focused,
                );
                if self.evaluate_incoming_msg_notification(Utc::now(), ch_notify_level, is_mention, focused, parent)
                    == NotificationDecision::Deliver
                {
                    let (title, preview) = Self::format_desktop_notification_payload(
                        locale,
                        &sender_name,
                        (&ch_name, ch_is_dm, ch_is_group_dm),
                        &body_preview,
                        &atts,
                        meeting_title.as_deref(),
                    );
                    let notif_id = msg_id.to_string();
                    self.record_notification_click_target(notif_id.clone(), channel_id, parent, msg_id);
                    if !focused {
                        self.desktop_attention_seq
                            .set(self.desktop_attention_seq.get_untracked().wrapping_add(1));
                    }
                    oarchat_nshm::dispatch_native_notification_with_status(
                        &notif_id,
                        &title,
                        &preview,
                        false,
                        move |perm| {
                            use nsh_core::notifications::NotificationPermission as Perm;
                            match perm {
                                Perm::Denied => {
                                    self.notification_permission_denied.try_set(true);
                                }
                                Perm::Granted => {
                                    self.notification_permission_denied.try_set(false);
                                }
                                _ => {}
                            }
                        },
                    );
                }
            }
        }
        fn ws_on_msg_updated(self, locale: Locale, message: MessageDto) {
            let mut found_ch = false;
            if self.channels.with_untracked(|chs| {
                if let Some(ch) = chs.iter().find(|c| c.id == message.channel_id) {
                    found_ch = true;
                    ch.cleared_before_seq > 0 && message.seq <= ch.cleared_before_seq
                } else {
                    false
                }
            }) {
                return;
            }
            let mut updated = live_api::message_from_dto(&message, locale);
            let existing_client_key = self
                .messages
                .with_untracked(|all| all.iter().find(|m| m.id == updated.id).and_then(|m| m.client_key))
                .or_else(|| {
                    self.threads_list.with_untracked(|ts| {
                        ts.iter().find(|m| m.id == updated.id).and_then(|m| m.client_key)
                    })
                });
            if updated.client_key.is_none() {
                updated.client_key = existing_client_key;
            }
            let parsed_meeting = message.body.get("meeting").and_then(|meeting_val| {
                serde_json::from_value::<oarchat_protocol::models::MeetingCardDto>(
                    meeting_val.clone(),
                )
                .ok()
            });
            self.meeting_cards.update(|m| {
                if let Some(card) = parsed_meeting {
                    m.insert(updated.id, card.clone());
                    if let Some(ck) = updated.client_key {
                        m.insert(ck, card);
                    }
                } else {
                    m.remove(&updated.id);
                    if let Some(ck) = updated.client_key {
                        m.remove(&ck);
                    }
                }
            });
            let parsed_notebook = message.body.get("notebook_card").and_then(|nb_val| {
                serde_json::from_value::<oarchat_protocol::notebook::NotebookCardDto>(
                    nb_val.clone(),
                )
                .ok()
            });
            self.notebook_cards.update(|m| {
                if let Some(card) = parsed_notebook {
                    m.insert(updated.id, card.clone());
                    if let Some(ck) = updated.client_key {
                        m.insert(ck, card);
                    }
                } else {
                    m.remove(&updated.id);
                    if let Some(ck) = updated.client_key {
                        m.remove(&ck);
                    }
                }
            });
            let parsed_card = crate::live_api::extract_structured_card_from_body(&message.body);
            self.structured_cards.update(|m| {
                if let Some(card) = parsed_card {
                    m.insert(updated.id, card.clone());
                    if let Some(ck) = updated.client_key {
                        m.insert(ck, card);
                    }
                } else {
                    m.remove(&updated.id);
                    if let Some(ck) = updated.client_key {
                        m.remove(&ck);
                    }
                }
            });
            if found_ch {
                let is_guest = self.is_workspace_guest_untracked();
                let parsed_analytics = message.body.get("analytics_card").and_then(|an_val| {
                    serde_json::from_value::<oarchat_protocol::AnalyticsCardDto>(an_val.clone())
                        .ok()
                });
                self.analytics_cards.update(|m| {
                    if let Some(card) = parsed_analytics {
                        let effective = if is_guest {
                            oarchat_protocol::AnalyticsCardDto::redacted_placeholder()
                        } else {
                            card
                        };
                        m.insert(updated.id, effective.clone());
                        if let Some(ck) = updated.client_key {
                            m.insert(ck, effective);
                        }
                    } else {
                        m.remove(&updated.id);
                        if let Some(ck) = updated.client_key {
                            m.remove(&ck);
                        }
                    }
                });
                let parsed_monitor = message.body.get("monitor_card").and_then(|mon_val| {
                    serde_json::from_value::<oarchat_protocol::MonitorCardDto>(mon_val.clone())
                        .ok()
                });
                self.monitor_cards.update(|m| {
                    if let Some(card) = parsed_monitor {
                        let effective = if is_guest {
                            oarchat_protocol::MonitorCardDto::redacted_placeholder()
                        } else {
                            card
                        };
                        m.insert(updated.id, effective.clone());
                        if let Some(ck) = updated.client_key {
                            m.insert(ck, effective);
                        }
                    } else {
                        m.remove(&updated.id);
                        if let Some(ck) = updated.client_key {
                            m.remove(&ck);
                        }
                    }
                });
                let parsed_issue = message.body.get("issue_card").and_then(|iss_val| {
                    serde_json::from_value::<oarchat_protocol::IssueCardDto>(iss_val.clone()).ok()
                });
                self.issue_cards.update(|m| {
                    if let Some(card) = parsed_issue {
                        let effective = if is_guest && card.is_restricted_for_guest() {
                            oarchat_protocol::IssueCardDto::redacted_placeholder()
                        } else {
                            card
                        };
                        m.insert(updated.id, effective.clone());
                        if let Some(ck) = updated.client_key {
                            m.insert(ck, effective);
                        }
                    } else {
                        m.remove(&updated.id);
                        if let Some(ck) = updated.client_key {
                            m.remove(&ck);
                        }
                    }
                });
            }
            let parsed_em = message.body.get("email_meta").and_then(|v| {
                serde_json::from_value::<oarchat_protocol::EmailMessageMetaDto>(v.clone()).ok()
            });
            self.email_metas.update(|m| {
                if let Some(meta) = parsed_em {
                    m.insert(updated.id, meta.clone());
                    if let Some(ck) = updated.client_key {
                        m.insert(ck, meta);
                    }
                } else {
                    m.remove(&updated.id);
                    if let Some(ck) = updated.client_key {
                        m.remove(&ck);
                    }
                }
            });
            let active_ch = self.active_channel_id.get_untracked();
            let is_saved = self.saved_ids.with_untracked(|s| s.contains(&updated.id));
            let (in_all, prev_pin) = self.messages.with_untracked(|all| all.iter().find(|m| m.id == updated.id).map_or((false, None), |m| (true, Some(m.pinned))));
            let prev_pinned = prev_pin
                .or_else(|| self.pinned_items.with_untracked(|p| p.iter().any(|m| m.id == updated.id)).then_some(true))
                .or_else(|| (updated.channel_id == active_ch).then_some(false));
            let has_inflight_local_edit = self
                .message_edit_confirmed_base
                .with(|m| m.contains_key(&updated.id));
            if has_inflight_local_edit {
                // Record the server-observed body into `message_edit_confirmed_base` as a fallback
                // rollback baseline while no HTTP confirmation in this batch has superseded it.
                let server_snap = MessageEditSnapshot {
                    body: updated.body.clone(),
                    edited: updated.edited,
                    edited_at: updated.edited_at,
                };
                self.message_edit_confirmed_base.with(|m| {
                    if let Some(entry) = m.get_mut(&updated.id)
                        && !entry.2
                    {
                        entry.1 = server_snap;
                    }
                });
            }
            if in_all {
                self.messages.update(|all| {
                    if let Some(slot) = all.iter_mut().find(|m| m.id == updated.id) {
                        updated.client_key = slot.client_key;
                        updated.saved = slot.saved || is_saved;
                        if has_inflight_local_edit {
                            // Keep optimistic body/edited text while a newer local edit is still
                            // in flight so an earlier edit's WS echo never flickers or overwrites it.
                            updated.body = slot.body.clone();
                            updated.edited = slot.edited;
                            updated.edited_at = slot.edited_at;
                        }
                        if updated.reply_to.is_none() {
                            updated.reply_to = slot.reply_to.clone();
                        }
                        if updated.sender_title.is_none() {
                            updated.sender_title = slot.sender_title.clone();
                        }
                        if updated.sender_avatar_url.is_none() {
                            updated.sender_avatar_url = slot.sender_avatar_url.clone();
                        }
                        for rx in &mut updated.reactions {
                            if let Some(p) = slot.reactions.iter().find(|p| p.emoji == rx.emoji) { rx.mine = p.mine; }
                        }
                        *slot = updated.clone();
                    }
                });
            } else if has_inflight_local_edit
                && let Some(cur_snap) = self.find_message_edit_snapshot_untracked(updated.id)
            {
                updated.body = cur_snap.body;
                updated.edited = cur_snap.edited;
                updated.edited_at = cur_snap.edited_at;
            }
            self.sync_message_updated_in_secondary_lists(&updated);
            let ws_pin_seq = crate::local_cache::next_cache_op_seq();
            self.ws_pin_state_seq.with(|map| {
                if map.len() >= 512 {
                    map.clear();
                }
                map.insert(updated.id, (updated.channel_id, ws_pin_seq, updated.pinned));
            });
            self.pin_sync.with(|map| {
                if let Some(entry) = map.get_mut(&updated.id) {
                    entry.server_observed = Some(updated.pinned);
                    entry.baseline_pinned = updated.pinned;
                    entry.baseline_item = updated.pinned.then(|| updated.clone());
                    if !updated.pinned {
                        entry.baseline_meta = None;
                    }
                }
            });
            if prev_pinned.is_some_and(|prev| prev != updated.pinned) {
                update_vec_item(self.channels, |c| c.id == updated.channel_id, |ch| {
                    ch.pinned_count = if updated.pinned { ch.pinned_count.saturating_add(1) } else { ch.pinned_count.saturating_sub(1) };
                });
            }
        }
        fn ws_on_reaction_updated(self, message_id: Uuid, reactions: Vec<ReactionDto>, user_id: Uuid, emoji: String, active: bool) {
            let is_self = self.current_user_id.get_untracked() == Some(user_id);
            let next = self.messages.with_untracked(|all| {
                let m = all.iter().find(|m| m.id == message_id)?;
                let mapped: Vec<ReactionItem> = reactions.into_iter().map(|r| ReactionItem {
                    mine: if is_self && r.emoji == emoji { active } else { m.reactions.iter().find(|p| p.emoji == r.emoji).map_or(r.mine, |p| p.mine) },
                    emoji: r.emoji, count: r.count.max(0) as u32,
                }).collect();
                (m.reactions != mapped).then_some(mapped)
            });
            if let Some(mapped) = next {
                let mut snap = None;
                self.messages.update(|all| { if let Some(m) = all.iter_mut().find(|m| m.id == message_id) { m.reactions = mapped; snap = Some(m.clone()); } });
                if let Some(s) = snap { self.sync_message_updated_in_secondary_lists(&s); }
            }
        }
        pub(crate) fn apply_user_profile_update(
            self,
            user_id: Uuid,
            display_name: String,
            avatar_file_id: Option<Uuid>,
            title: Option<String>,
        ) {
            let avatar_ref = avatar_file_id.map(|fid| format!("file:{fid}"));
            let next_title = title.clone().unwrap_or_default();
            let next_title_opt = (!next_title.trim().is_empty()).then(|| next_title.clone());
            let is_me = self.current_user_id.get_untracked() == Some(user_id);

            let prev_fid = if is_me {
                self.current_user_avatar_url
                    .with_untracked(|cur| parse_avatar_file_id(cur.as_deref()))
            } else {
                self.members.with_untracked(|ms| {
                    ms.iter()
                        .find(|m| m.id == user_id)
                        .and_then(|m| parse_avatar_file_id(m.avatar_url.as_deref()))
                })
            };
            if let Some(old_fid) = prev_fid
                && Some(old_fid) != avatar_file_id
            {
                self.evict_resolved_avatar_url(old_fid);
            }

            // Always fetch the updated avatar for ANY user (self or teammate) with high priority,
            // clearing any prior negative-cache entry so avatar swaps appear immediately.
            if let Some(new_fid) = avatar_file_id {
                self.file_url_negative_cache.with(|c| {
                    c.remove(&(new_fid, MediaVariant::Thumbnail));
                    c.remove(&(new_fid, MediaVariant::Original));
                });
                self.avatar_auto_retry_counts.with(|m| {
                    m.remove(&new_fid);
                });
                live_api::resolve_avatar_media_url_priority(self, new_fid, true);
            }

            batch(|| {
                if is_me {
                    if let Some(fid) = avatar_file_id {
                        let keep_preset = self.current_avatar_preset_file_id.get_untracked() == Some(fid)
                            || self
                                .current_user_avatar_url
                                .with_untracked(|cur| cur.as_deref() == avatar_ref.as_deref());
                        if !keep_preset {
                            self.current_avatar_preset.set(None);
                            self.current_avatar_preset_file_id.set(None);
                        }
                    } else {
                        self.current_avatar_preset.set(None);
                        self.current_avatar_preset_file_id.set(None);
                    }
                    self.current_user_name.set(display_name.clone());
                    self.current_user_title.set(next_title.clone());
                    self.current_user_avatar_url.set(avatar_ref.clone());
                }

                update_vec_item(self.members, |m| m.id == user_id, |m| {
                    m.display_name = display_name.clone();
                    m.title = next_title.clone();
                    m.avatar_url = avatar_ref.clone();
                });

                let me_uid = self.current_user_id.get_untracked();
                self.channels.update(|chs| {
                    for ch in chs.iter_mut() {
                        let mut touched = false;
                        for p in &mut ch.participants {
                            if p.id == user_id {
                                p.display_name = display_name.clone();
                                p.title = next_title_opt.clone();
                                p.avatar_url = avatar_ref.clone();
                                touched = true;
                            }
                        }
                        if touched && ch.kind == "dm" && !ch.is_group_direct() && me_uid != Some(user_id) {
                            let others: Vec<&str> = ch
                                .participants
                                .iter()
                                .filter(|p| me_uid != Some(p.id))
                                .map(|p| p.display_name.as_str())
                                .collect();
                            if !others.is_empty() {
                                ch.name = others.join(", ");
                            }
                        }
                        if let Some(ref mut lp) = ch.last_message_preview
                            && lp.sender_id == Some(user_id)
                        {
                            lp.sender_name = display_name.clone();
                        }
                    }
                });

                for sig in [
                    self.messages,
                    self.saved_items,
                    self.later_items,
                    self.pinned_items,
                    self.mentions_list,
                    self.threads_list,
                    self.search_results,
                ] {
                    let has_any = sig.with_untracked(|list| {
                        list.iter()
                            .any(|m| !m.is_webhook && m.sender_id == Some(user_id))
                    });
                    if has_any {
                        sig.update(|list| {
                            for m in list.iter_mut() {
                                if !m.is_webhook && m.sender_id == Some(user_id) {
                                    m.sender_name = display_name.clone();
                                    m.sender_title = next_title_opt.clone();
                                    m.sender_avatar_url = avatar_ref.clone();
                                }
                            }
                        });
                    }
                }

                let has_files = self
                    .workspace_files
                    .with_untracked(|fs| fs.iter().any(|f| f.uploader_id == Some(user_id)));
                if has_files {
                    self.workspace_files.update(|fs| {
                        for f in fs.iter_mut() {
                            if f.uploader_id == Some(user_id) {
                                f.uploader = display_name.clone();
                                f.uploader_avatar_url = avatar_ref.clone();
                            }
                        }
                    });
                }
            });

            let ws_id = self.active_workspace_id.get_untracked();
            if !ws_id.is_nil() {
                crate::local_cache::update_cached_workspace_member_profile(
                    ws_id,
                    user_id,
                    display_name,
                    avatar_file_id,
                    next_title_opt,
                );
            }
        }
        fn ws_on_profile_updated(self, user_id: Uuid, display_name: String, avatar_file_id: Option<Uuid>, title: Option<String>) {
            self.apply_user_profile_update(user_id, display_name, avatar_file_id, title);
        }
        pub fn apply_ws_events_batch(self, events: Vec<WsServerEvent>) {
            if events.is_empty() { return; }
            batch(|| {
                let (mut presence, mut others) = (Vec::new(), Vec::with_capacity(events.len()));
                for ev in events {
                    if let WsServerEvent::PresenceUpdate { user_id, status, .. } = ev {
                        presence.push((user_id, status.eq_ignore_ascii_case("online")));
                    } else { others.push(ev); }
                }
                if !presence.is_empty() { self.set_users_online_batch(&presence); }
                for ev in others { self.apply_ws_event_inner(ev); }
            });
        }
        pub fn push_local_ephemeral(
            self,
            channel_id: Uuid,
            sender_name: String,
            icon_emoji: Option<String>,
            text: String,
            card: Option<oarchat_protocol::StructuredCardDto>,
        ) {
            let item = EphemeralMessageItem {
                id: Uuid::new_v4(),
                channel_id,
                sender_name,
                icon_emoji,
                text,
                card,
                created_at: Utc::now(),
            };
            self.ephemeral_messages.update(|list| {
                list.push(item);
                if list.len() > 24 {
                    let excess = list.len() - 24;
                    list.drain(0..excess);
                }
            });
        }
        pub fn dismiss_ephemeral(self, id: Uuid) {
            self.ephemeral_messages.update(|list| list.retain(|e| e.id != id));
        }
        pub fn apply_ws_event(self, event: WsServerEvent) { batch(|| self.apply_ws_event_inner(event)); }
        fn apply_ws_event_inner(self, event: WsServerEvent) {
            let locale = self.locale.get_untracked();
            match event {
                WsServerEvent::MessageCreated { channel_id, message, direct_mentions, parent_reply_count } => self.ws_on_msg_created(locale, channel_id, *message, direct_mentions, parent_reply_count),
                WsServerEvent::MessageEphemeral { id, channel_id, target_user_id, sender_name, icon_emoji, text, card, created_at } => {
                    if self.current_user_id.get_untracked().is_none_or(|me| me == target_user_id) {
                        self.ephemeral_messages.update(|list| {
                            if !list.iter().any(|e| e.id == id) {
                                list.push(EphemeralMessageItem {
                                    id,
                                    channel_id,
                                    sender_name,
                                    icon_emoji,
                                    text,
                                    card: card.map(|b| *b),
                                    created_at,
                                });
                                if list.len() > 24 {
                                    let excess = list.len() - 24;
                                    list.drain(0..excess);
                                }
                            }
                        });
                    }
                }
                WsServerEvent::MessageUpdated { message, .. } => self.ws_on_msg_updated(locale, *message),
                WsServerEvent::MessageDeleted { channel_id, message_id, parent_id, parent_reply_count } => {
                    let _ = self.remove_deleted_message_local(Some(channel_id), message_id, parent_id, parent_reply_count, true, true);
                }
                WsServerEvent::ReactionUpdated { message_id, reactions, user_id, emoji, active, .. } => self.ws_on_reaction_updated(message_id, reactions, user_id, emoji, active),
                WsServerEvent::PresenceUpdate { user_id, status, .. } => self.set_user_online(user_id, status.eq_ignore_ascii_case("online")),
                WsServerEvent::Typing { channel_id, user_id, user_name } => {
                    if channel_id == self.active_channel_id.get_untracked() && self.current_user_id.get_untracked() != Some(user_id) {
                        let next_gen = self.typing_indicator_gen.with(|g| { *g = g.wrapping_add(1); *g });
                        self.typing_indicator.set(Some(self.tr_args("typingIndicatorSingle", &[("name", &user_name)])));
                        spawn_delayed(4000, move || { if self.typing_indicator_gen.get() == next_gen { self.typing_indicator.set(None); } });
                    }
                }
                WsServerEvent::Hello { .. } | WsServerEvent::Pong => {
                    self.ws_last_rx_ms.replace(Utc::now().timestamp_millis());
                    if !self.ws_connected.get_untracked() {
                        self.ws_connected.set(true);
                        self.ws_connecting.set(false);
                        self.ws_consecutive_failures.set(0);
                        self.clear_connection_grace_window();
                        crate::live_api_ext::retry_failed_orphan_file_deletes(self);
                    }
                }
                WsServerEvent::MessageAck { client_msg_id, message_id, seq, .. } => {
                    crate::local_cache::remove_outbox_entry(client_msg_id);
                    self.end_pending_outbox_grace(client_msg_id);
                    self.end_pending_outbox_grace(message_id);
                    let mut acked_root_channel: Option<Uuid> = None;
                    if self.messages.with_untracked(|all| {
                        all.iter().any(|m| {
                            (m.id == client_msg_id || m.client_key == Some(client_msg_id))
                                && (m.id != message_id || m.seq != seq || m.pending_outbox)
                        })
                    }) {
                        self.messages.update(|all| {
                            if let Some(idx) = all.iter().position(|m| {
                                m.id == client_msg_id || m.client_key == Some(client_msg_id)
                            }) {
                                let mut m = all[idx].clone();
                                if m.parent_id.is_none() {
                                    acked_root_channel = Some(m.channel_id);
                                }
                                m.client_key = m.client_key.or(Some(client_msg_id));
                                m.id = message_id;
                                m.seq = seq;
                                m.pending_outbox = false;
                                let new_key = msg_sort_key(&m);
                                let prev_ok = idx == 0 || msg_sort_key(&all[idx - 1]) <= new_key;
                                let next_ok = idx + 1 >= all.len()
                                    || new_key <= msg_sort_key(&all[idx + 1]);
                                if prev_ok && next_ok {
                                    all[idx] = m;
                                } else {
                                    all.remove(idx);
                                    insert_message_sorted(all, m);
                                }
                            }
                        });
                    } else if seq > 0 {
                        acked_root_channel = self.messages.with_untracked(|all| {
                            all.iter()
                                .find(|m| {
                                    (m.id == message_id
                                        || m.id == client_msg_id
                                        || m.client_key == Some(client_msg_id))
                                        && m.parent_id.is_none()
                                })
                                .map(|m| m.channel_id)
                        });
                    }
                    self.remap_optimistic_message_refs(client_msg_id, message_id);
                    if let Some(ch_id) = acked_root_channel
                        && seq > 0
                    {
                        update_vec_item(self.channels, |c| c.id == ch_id, |ch| {
                            ch.last_seq = ch.last_seq.max(seq);
                        });
                        if self.active_channel_id.get_untracked() == ch_id
                            && !self.show_scroll_to_bottom.get_untracked()
                            && self.channel_has_newer_gap.get_untracked() != Some(ch_id)
                        {
                            crate::live_api_ext::mark_channel_read_up_to_live(
                                self,
                                ch_id,
                                Some(seq),
                            );
                        }
                    }
                }
                WsServerEvent::ChannelRead { channel_id, last_read_seq, .. } => {
                    self.channel_read_sync.with(|m| {
                        let e = m.entry(channel_id).or_default();
                        e.confirmed_seq = e.confirmed_seq.max(last_read_seq);
                        if e.inflight_seq <= e.confirmed_seq {
                            e.inflight_seq = 0;
                        }
                        if e.failed_seq <= e.confirmed_seq {
                            e.failed_seq = 0;
                        }
                    });
                    let mut needs_partial_refresh = false;
                    let mut is_full_read = false;
                    let mut effective_read_seq = last_read_seq;
                    if let Some((cur_last_seq, cur_read_seq)) = self.channels.with_untracked(|chs| {
                        chs.iter()
                            .find(|c| c.id == channel_id)
                            .map(|c| (c.last_seq, c.last_read_seq))
                    }) {
                        effective_read_seq = cur_read_seq.max(last_read_seq);
                        is_full_read = effective_read_seq >= cur_last_seq;
                    }
                    if self.channels.with_untracked(|chs| chs.iter().find(|c| c.id == channel_id).is_some_and(|c| {
                        let nr = c.last_read_seq.max(last_read_seq);
                        let cap = (c.last_seq - nr).max(0) as u32;
                        nr != c.last_read_seq
                            || (nr >= c.last_seq && (c.unread_count > 0 || c.mention_count > 0))
                            || c.unread_count > cap
                            || c.mention_count > cap
                    })) {
                        update_vec_item(self.channels, |c| c.id == channel_id, |c| {
                            let prev_read = c.last_read_seq;
                            c.last_read_seq = c.last_read_seq.max(last_read_seq);
                            if c.last_read_seq >= c.last_seq {
                                c.unread_count = 0;
                                c.mention_count = 0;
                            } else {
                                let remaining_cap = (c.last_seq - c.last_read_seq).max(0) as u32;
                                c.unread_count = c.unread_count.min(remaining_cap);
                                c.mention_count = c.mention_count.min(remaining_cap);
                                if c.last_read_seq > prev_read
                                    && (c.unread_count > 0 || c.mention_count > 0)
                                {
                                    needs_partial_refresh = true;
                                }
                            }
                        });
                    }
                    if self
                        .external_channel_unread_counts
                        .with_untracked(|ext| ext.contains_key(&channel_id))
                    {
                        self.external_channel_unread_counts.update(|ext| {
                            if let Some(entry) = ext.get_mut(&channel_id) {
                                if entry.max_seq <= 0 || last_read_seq >= entry.max_seq {
                                    ext.remove(&channel_id);
                                } else {
                                    let cap = (entry.max_seq - last_read_seq).max(0) as u32;
                                    entry.count = entry.count.min(cap);
                                    if entry.count == 0 {
                                        ext.remove(&channel_id);
                                    }
                                }
                            }
                        });
                    }
                    self.mark_channel_mentions_read_local(channel_id, effective_read_seq);
                    self.clear_channel_threads_read_local(
                        channel_id,
                        effective_read_seq,
                        is_full_read,
                    );
                    if self.active_channel_id.get_untracked() == channel_id {
                        if is_full_read {
                            if self.unread_below_count.get_untracked() != 0 {
                                self.unread_below_count.set(0);
                            }
                            if self.first_unread_message_id.get_untracked().is_some() {
                                self.first_unread_message_id.set(None);
                            }
                        } else {
                            let me_uid = self.current_user_id.get_untracked();
                            let (remaining_in_ram, next_first) =
                                self.messages.with_untracked(|all| {
                                    let mut count = 0u32;
                                    let mut first: Option<(i64, Uuid)> = None;
                                    for m in all {
                                        if m.channel_id == channel_id
                                            && m.parent_id.is_none()
                                            && m.seq > effective_read_seq
                                            && (m.is_webhook
                                                || me_uid.is_none_or(|me| m.sender_id != Some(me)))
                                        {
                                            count = count.saturating_add(1);
                                            if first.is_none_or(|(s, _)| m.seq < s) {
                                                first = Some((m.seq, m.id));
                                            }
                                        }
                                    }
                                    (count, first.map(|(_, id)| id))
                                });
                            if self.channel_has_newer_gap.get_untracked() != Some(channel_id) {
                                let cur_below = self.unread_below_count.get_untracked();
                                if cur_below > remaining_in_ram {
                                    self.unread_below_count.set(remaining_in_ram);
                                }
                            }
                            if let Some(cur_first) = self.first_unread_message_id.get_untracked() {
                                let cur_first_covered = self.messages.with_untracked(|all| {
                                    all.iter()
                                        .find(|m| m.id == cur_first)
                                        .is_some_and(|m| m.seq <= effective_read_seq)
                                });
                                if cur_first_covered {
                                    self.first_unread_message_id.set(next_first);
                                }
                            }
                        }
                    }
                    self.persist_confirmed_channel_read_in_caches(channel_id, last_read_seq);
                    if needs_partial_refresh {
                        crate::live_api_ext::schedule_coalesced_channel_counts_refresh(
                            self,
                            self.active_workspace_id.get_untracked(),
                        );
                    }
                }
                WsServerEvent::ThreadRead { root_message_id, last_read_seq, .. } => {
                    self.thread_read_sync.with(|m| {
                        let e = m.entry(root_message_id).or_default();
                        e.confirmed_seq = e.confirmed_seq.max(last_read_seq);
                        if e.inflight_seq <= e.confirmed_seq {
                            e.inflight_seq = 0;
                        }
                        if e.failed_seq <= e.confirmed_seq {
                            e.failed_seq = 0;
                        }
                    });
                    let last_reply_seq = self
                        .threads_meta
                        .with_untracked(|meta| {
                            meta.get(&root_message_id).map_or(0, |t| t.last_reply_seq)
                        })
                        .max(self.messages.with_untracked(|all| {
                            all.iter()
                                .filter(|m| m.parent_id == Some(root_message_id))
                                .map(|m| m.seq)
                                .max()
                                .unwrap_or(0)
                        }));
                    let is_full = last_reply_seq == 0 || last_read_seq >= last_reply_seq;
                    let had_unread = self
                        .thread_unread_counts
                        .with_untracked(|m| m.get(&root_message_id).copied().unwrap_or(0));
                    if is_full {
                        if had_unread > 0 {
                            self.thread_unread_counts.update(|m| {
                                m.remove(&root_message_id);
                            });
                        }
                        if self.active_thread_root_id.get_untracked() == Some(root_message_id)
                            && self.thread_unread_below_count.get_untracked() != 0
                        {
                            self.thread_unread_below_count.set(0);
                        }
                    } else if had_unread > 0 && self.is_live_connected_untracked() {
                        crate::live_api::fetch_threads(self);
                    }
                    let cleared_mentions = self.clear_thread_reply_mentions_up_to_local(
                        Some(root_message_id),
                        (!is_full && last_read_seq > 0).then_some(last_read_seq),
                    );
                    if (cleared_mentions || !is_full) && self.is_live_connected_untracked() {
                        crate::live_api_ext::schedule_coalesced_channel_counts_refresh(
                            self,
                            self.active_workspace_id.get_untracked(),
                        );
                    }
                }
                WsServerEvent::ChannelGranted {
                    channel_id,
                    workspace_id,
                    channel_kind,
                    notify_level,
                    ..
                } => {
                    let seq = crate::local_cache::next_cache_op_seq();
                    if let Some(cid) = channel_id {
                        self.mark_channel_rejoined(cid, seq);
                        if channel_kind.is_some() || notify_level.is_some() {
                            self.pending_granted_channel_hints.with(|m| {
                                m.insert(
                                    cid,
                                    (
                                        channel_kind.unwrap_or_default(),
                                        notify_level.unwrap_or_else(|| "inherit".to_string()),
                                    ),
                                );
                            });
                        }
                        if let Some(wid) = workspace_id {
                            self.record_known_workspace_channel(wid, cid);
                        }
                    } else if let Some(wid) = workspace_id {
                        self.mark_workspace_wildcard_grant(wid, seq);
                    }
                    if let Some(wid) = workspace_id {
                        self.mark_workspace_channels_sync(wid, seq);
                    }
                    if self.is_live_connected_untracked() {
                        let known = workspace_id.is_some_and(|wid| self.workspaces.with_untracked(|ws| ws.iter().any(|w| w.id == wid)));
                        if self.active_workspace_id.get_untracked().is_nil() || (workspace_id.is_some() && !known) {
                            live_api::refresh_workspaces_and_hydrate(self, workspace_id);
                        } else { live_api::refresh_workspace_channels_only(self); }
                    }
                }
                WsServerEvent::ChannelsSync { .. } | WsServerEvent::ChannelsSynced { .. } => {
                    if self.is_live_connected_untracked() {
                        if self.active_workspace_id.get_untracked().is_nil() { live_api::refresh_workspaces_and_hydrate(self, None); }
                        else { live_api::refresh_workspace_channels_only(self); }
                    }
                }
                WsServerEvent::ChannelRevoked { channel_id, .. } => self.purge_channel_state(channel_id),
                WsServerEvent::UserProfileUpdated { user_id, display_name, avatar_file_id, title, .. } => self.ws_on_profile_updated(user_id, display_name, avatar_file_id, title),
                WsServerEvent::WorkspaceUpdated { workspace_id, workspace } => {
                    update_vec_item(self.workspaces, |w| w.id == workspace_id, |w| { w.name = workspace.name.clone(); w.slug = workspace.slug.clone(); });
                    if self.active_workspace_id.get_untracked() == workspace_id { self.sync_rename_workspace_input_if_idle(workspace.name); }
                }
                WsServerEvent::WorkspaceRevoked { workspace_id, .. } => {
                    let seq = crate::local_cache::next_cache_op_seq();
                    self.mark_workspace_revoked(workspace_id, seq);
                    crate::live_api_ext::purge_private_media_caches();
                    if let Some(revoked_cids) = self
                        .known_workspace_channels
                        .with(|m| m.remove(&workspace_id))
                        && self
                            .external_channel_unread_counts
                            .with_untracked(|ext| revoked_cids.iter().any(|cid| ext.contains_key(cid)))
                    {
                        self.external_channel_unread_counts.update(|ext| {
                            ext.retain(|cid, _| !revoked_cids.contains(cid));
                        });
                    }
                    crate::local_cache::purge_workspace_channels_at(workspace_id, seq);
                    if let Some(uid) = self.current_user_id.get_untracked().filter(|u| !u.is_nil()) {
                        crate::notebook_state::clear_persisted_notebook_offline_queue_for_workspace(
                            uid,
                            &self.api_base_url.get_untracked(),
                            workspace_id,
                        );
                    }
                    let was_active = self.active_workspace_id.get_untracked() == workspace_id;
                    let mut next_first = None;
                    self.workspaces.update(|list| { list.retain(|w| w.id != workspace_id); next_first = list.first().cloned(); });
                    if was_active {
                        self.clear_active_workspace_view_state();
                        self.analytics.reset();
                        self.monitor.reset();
                        self.issues.reset();
                        if let Some(first) = next_first {
                            self.active_workspace_id.set(first.id);
                            self.rename_workspace_input.set(first.name);
                            self.persist_boot_snapshot();
                            live_api::hydrate_active_workspace(self);
                            if self.live_mode.get_untracked()
                                && (self.rail_view.get_untracked() == RailView::Notebook
                                    || self.right_panel.get_untracked()
                                        == RightPanel::ChannelNotebook
                                    || self.notebook.is_unlocked_untracked())
                            {
                                crate::notebook_api::hydrate_notebook(self);
                            }
                            let rv_now = self.rail_view.get_untracked();
                            let active_app_now = self.active_workspace_app.get_untracked();
                            if rv_now == RailView::Analytics
                                || (rv_now == RailView::Apps
                                    && active_app_now == Some(WorkspaceAppId::Pulse))
                            {
                                if self.is_workspace_guest_untracked() {
                                    self.active_workspace_app.set(None);
                                    if !self.has_visible_workspace_apps_untracked()
                                        || rv_now == RailView::Analytics
                                    {
                                        self.rail_view.set(RailView::Home);
                                    }
                                } else {
                                    crate::analytics_api::hydrate_analytics(self, true);
                                }
                            } else if rv_now == RailView::Apps
                                && active_app_now == Some(WorkspaceAppId::Beacon)
                            {
                                if self.is_workspace_guest_untracked() {
                                    self.active_workspace_app.set(None);
                                    if !self.has_visible_workspace_apps_untracked() {
                                        self.rail_view.set(RailView::Home);
                                    }
                                } else {
                                    crate::monitor_api::hydrate_monitor(self, true);
                                }
                            } else if rv_now == RailView::Apps
                                && active_app_now == Some(WorkspaceAppId::Issues)
                            {
                                if self.is_workspace_guest_untracked() {
                                    self.active_workspace_app.set(None);
                                    if !self.has_visible_workspace_apps_untracked() {
                                        self.rail_view.set(RailView::Home);
                                    }
                                } else {
                                    crate::issues_api::hydrate_issues(self, true);
                                }
                            } else if rv_now == RailView::Apps
                                && !self.has_visible_workspace_apps_untracked()
                            {
                                self.active_workspace_app.set(None);
                                self.rail_view.set(RailView::Home);
                            }
                        } else {
                            self.active_workspace_id.set(Uuid::nil());
                            self.active_workspace_app.set(None);
                            self.rail_view.set(RailView::Home);
                            self.monitor.mobile_node_open.set(false);
                            self.persist_boot_snapshot();
                        }
                    } else {
                        self.persist_boot_snapshot();
                    }
                    self.toast_warn("toastWorkspaceRemoved");
                }
                WsServerEvent::NotebookVaultUpdated {
                    target_user_id,
                    vault_version,
                } => {
                    if self.is_live_connected_untracked()
                        && self.current_user_id.get_untracked() == Some(target_user_id)
                        && self
                            .notebook
                            .vault_dto
                            .with_untracked(|v| v.as_ref().is_none_or(|d| d.vault_version < vault_version))
                        && (self.rail_view.get_untracked() == RailView::Notebook
                            || self.right_panel.get_untracked() == RightPanel::ChannelNotebook
                            || self.notebook.vault_stage.get_untracked()
                                == crate::notebook_state::NotebookVaultStage::Unlocked)
                    {
                        crate::notebook_api::hydrate_notebook(self);
                    }
                }
                WsServerEvent::NotebookFoldersUpdated {
                    workspace_id,
                    target_user_id,
                } => {
                    if self.is_live_connected_untracked()
                        && self.active_workspace_id.get_untracked() == workspace_id
                        && self.current_user_id.get_untracked() == Some(target_user_id)
                        && (self.rail_view.get_untracked() == RailView::Notebook
                            || self.right_panel.get_untracked() == RightPanel::ChannelNotebook
                            || self.notebook.vault_stage.get_untracked()
                                == crate::notebook_state::NotebookVaultStage::Unlocked)
                    {
                        crate::notebook_api::handle_ws_folders_updated(self, workspace_id);
                    }
                }
                WsServerEvent::NotebookNoteUpserted {
                    workspace_id,
                    note_id,
                    version,
                    ..
                } => {
                    if self.is_live_connected_untracked()
                        && self.active_workspace_id.get_untracked() == workspace_id
                        && (self.rail_view.get_untracked() == RailView::Notebook
                            || self.right_panel.get_untracked() == RightPanel::ChannelNotebook
                            || self.notebook.vault_stage.get_untracked()
                                == crate::notebook_state::NotebookVaultStage::Unlocked)
                    {
                        crate::notebook_api::handle_ws_note_upserted(
                            self,
                            workspace_id,
                            note_id,
                            version,
                        );
                    }
                }
                WsServerEvent::NotebookNoteDeleted {
                    workspace_id,
                    note_id,
                    ..
                } => {
                    crate::notebook_api::handle_ws_note_deleted(self, workspace_id, note_id);
                }
                WsServerEvent::SupportConfigUpdated {
                    workspace_id,
                    enabled,
                    target_user_id,
                } => {
                    if let (Some(target), Some(me)) =
                        (target_user_id, self.current_user_id.get_untracked())
                        && target != me
                    {
                        return;
                    }
                    crate::support_api::handle_ws_support_config_updated(
                        self,
                        workspace_id,
                        enabled,
                    );
                }
                WsServerEvent::SupportSessionUpserted {
                    workspace_id,
                    session_id,
                    ..
                } => {
                    crate::support_api::handle_ws_support_session_upserted(
                        self,
                        workspace_id,
                        session_id,
                    );
                }
                WsServerEvent::SupportMessageCreated {
                    workspace_id,
                    session_id,
                    message,
                    ..
                } => {
                    crate::support_api::handle_ws_support_message_created(
                        self,
                        workspace_id,
                        session_id,
                        *message,
                    );
                }
                WsServerEvent::IssueUpserted {
                    workspace_id,
                    issue,
                    ..
                } => {
                    crate::issues_api::handle_ws_issue_upserted(self, workspace_id, *issue);
                }
                WsServerEvent::IssueDeleted {
                    workspace_id,
                    issue_id,
                    ..
                } => {
                    crate::issues_api::handle_ws_issue_deleted(self, workspace_id, issue_id);
                }
                WsServerEvent::Error { code, message, .. } => self.show_toast(api_error_text(locale, &code, Some(&message)), OpsToastTone::Error),
                WsServerEvent::SessionRevoked { target_user_id, reason, .. } => {
                    if let (Some(target), Some(me)) = (target_user_id, self.current_user_id.get_untracked())
                        && target != me
                    {
                        return;
                    }
                    if reason == "ip_blocked" {
                        self.ws_connected.set(false);
                        self.toast_warn("toastIpBlocked");
                    } else if reason == "session_expired" {
                        self.ws_connected.set(false);
                    } else {
                        self.clear_persisted_session();
                        self.auth_stage.set(AuthStage::SignIn);
                        self.toast_warn("toastSessionExpired");
                    }
                }
                WsServerEvent::Unknown => {}
            }
        }
        pub(crate) fn channel_attachment_kind(atts: &[AttachmentItem]) -> Option<String> {
            atts.first().map(|a| {
                let mime = a.mime.to_ascii_lowercase();
                if mime.starts_with("image/") || crate::attachments::is_raster_image_attachment(&a.name, &a.mime) {
                    "image".to_string()
                } else if mime.starts_with("video/") {
                    "video".to_string()
                } else {
                    "file".to_string()
                }
            })
        }
        pub(crate) fn sync_channel_draft_preview(self, channel_id: Uuid, text: &str, updated_at: DateTime<Utc>) {
            if channel_id.is_nil() { return; }
            let nonempty = !text.trim().is_empty();
            if nonempty {
                let next = ChannelDraftPreview { text: text.to_string(), updated_at };
                let changed = self.channel_drafts.with_untracked(|m| m.get(&channel_id) != Some(&next));
                if changed {
                    self.channel_drafts.update(|m| { m.insert(channel_id, next); });
                }
            } else if self.channel_drafts.with_untracked(|m| m.contains_key(&channel_id)) {
                self.channel_drafts.update(|m| { m.remove(&channel_id); });
            }
        }
        pub(crate) fn channel_draft_preview(self, channel_id: Uuid) -> Option<ChannelDraftPreview> {
            if channel_id.is_nil() { return None; }
            if self.active_channel_id.get() == channel_id {
                let cur = if self.editing_message_id.get().is_some() {
                    self.stashed_pre_edit_draft.with(|s| {
                        s.as_ref().map(|(d, _, _)| d.clone()).unwrap_or_default()
                    })
                } else {
                    self.composer_draft.get()
                };
                if !cur.trim().is_empty() {
                    let ts = self.channel_drafts.with(|m| m.get(&channel_id).map(|d| d.updated_at)).unwrap_or_else(Utc::now);
                    return Some(ChannelDraftPreview { text: cur, updated_at: ts });
                }
                return None;
            }
            self.channel_drafts.with(|m| m.get(&channel_id).cloned()).filter(|d| !d.text.trim().is_empty())
        }
        fn flush_prev_channel_draft(self, prev_cid: Uuid, update_known_set: bool) {
            if prev_cid.is_nil() { return; }
            // Never persist an uncommitted in-progress message edit as the channel's normal draft:
            // restore the stashed pre-edit draft first so the user's unsent text is preserved.
            if self.editing_message_id.get_untracked().is_some() {
                self.cancel_editing_in_composer();
            }
            let (draft, mentions) = (self.composer_draft.get_untracked(), self.composer_mentions.get_untracked());
            let nonempty = !draft.trim().is_empty();
            let was_known = self.known_nonempty_draft_channels.with(|s| s.contains(&prev_cid));
            let was_dirty = self.draft_dirty.replace(false);
            if nonempty || was_known || was_dirty {
                if update_known_set { self.known_nonempty_draft_channels.with(|s| { if nonempty { s.insert(prev_cid); } else { s.remove(&prev_cid); } }); }
                self.sync_channel_draft_preview(prev_cid, &draft, Utc::now());
                if !self.local_demo_active.get_untracked() {
                    crate::local_cache::persist_local_draft(prev_cid, draft.clone(), mentions.clone());
                }
                if self.is_live_connected_untracked() { crate::live_api_ext::save_live_draft(self, prev_cid, draft, mentions); }
            }
        }
        pub(crate) fn save_channel_scroll_anchor(self, channel_id: Uuid, msg_id: Option<Uuid>) {
            if channel_id.is_nil() { return; }
            let changed = self.channel_scroll_anchors.with_untracked(|m| m.get(&channel_id).copied() != msg_id);
            if !changed { return; }
            self.channel_scroll_anchors.update(|m| {
                match msg_id {
                    Some(id) => { m.insert(channel_id, id); }
                    None => { m.remove(&channel_id); }
                }
            });
        }
        pub fn trigger_channel_page_scroll(self, direction: i8) {
            let dir = direction.signum();
            if dir == 0 { return; }
            let next_seq = self.channel_page_scroll_req.get_untracked().1.wrapping_add(1).max(1);
            self.channel_page_scroll_req.set((dir, next_seq));
        }
        pub fn trigger_mobile_tab_scroll_to_top(self, tab: MobileTab) {
            let idx = match tab {
                MobileTab::Home => 0,
                MobileTab::Dms => 1,
                MobileTab::Threads => 2,
                MobileTab::Me => 3,
            };
            let next_seq = self.mobile_tab_scroll_top_req.get_untracked().1.wrapping_add(1).max(1);
            self.mobile_tab_scroll_top_req.set((idx, next_seq));
        }
        pub fn select_channel(self, channel_id: Uuid) {
            self.select_channel_internal(channel_id, true, false);
        }
        pub(crate) fn select_channel_auto(self, channel_id: Uuid) {
            self.select_channel_internal(channel_id, false, false);
        }
        pub(crate) fn select_channel_for_jump(self, channel_id: Uuid) {
            self.select_channel_internal(channel_id, true, true);
        }
        fn select_channel_internal(self, channel_id: Uuid, user_initiated: bool, for_jump: bool) {
            if user_initiated {
                let nav_seq = crate::local_cache::next_cache_op_seq();
                self.latest_channel_nav_seq.with(|latest| *latest = (*latest).max(nav_seq));
            }
            let prev_cid = self.active_channel_id.get_untracked();
            let (mut prev_read_seq, mut had_unread, mut ch_last_seq, mut ch_cleared, mut ch_pinned, mut ch_found) = (i64::MAX, false, 0i64, 0i64, 0u32, false);
            batch(|| {
                if prev_cid != channel_id {
                    self.invalidate_jump_context_requests();
                    self.flush_prev_channel_draft(prev_cid, true);
                    self.stash_active_channel_attachments(prev_cid);
                    self.reset_composer_ephemeral_preserving_attachments();
                } else if !for_jump {
                    self.invalidate_jump_context_requests();
                }
                // Stash active thread attachments BEFORE mutating `active_channel_id` so the
                // fallback `channel_id` attributes the thread to `prev_cid` when its root is not in RAM.
                self.stash_active_thread_attachments(self.active_thread_root_id.get_untracked());
                self.support.dismiss_all_popovers();
                self.support.mobile_chat_open.set(false);
                self.dismiss_workspace_app_transient_overlays(true);
                self.rail_view.set(RailView::Home);
                self.active_channel_id.set(channel_id);
                if self.channel_has_newer_gap.get_untracked() != Some(channel_id) {
                    self.channel_has_newer_gap.set(None);
                }
                let cur_ws = self.active_workspace_id.get_untracked();
                if !cur_ws.is_nil() && !channel_id.is_nil() {
                    self.last_active_channels.with(|m| { m.insert(cur_ws, channel_id); });
                }
                if prev_cid != channel_id {
                    self.restore_channel_attachments(channel_id);
                    crate::local_cache::load_local_draft(self, channel_id);
                    #[cfg(target_arch = "wasm32")]
                    self.persist_boot_snapshot_debounced();
                    #[cfg(not(target_arch = "wasm32"))]
                    self.persist_boot_snapshot();
                }
                self.notebook.panel_editing.set(false);
                self.right_panel.set(RightPanel::None);
                self.pad_sidebar_drawer_open.set(false);
                set_defaults!(
                    self.active_thread_root_id, self.thread_reply_draft, self.thread_emoji_open,
                    self.thread_editing_message_id, self.thread_editing_original_body, self.stashed_thread_pre_edit_draft,
                    self.emoji_picker_for_thread, self.emoji_target_message_id, self.reaction_picker_anchor,
                    self.context_menu_message_id, self.image_context_menu_key, self.link_context_menu_key, self.hovered_message_id,
                    self.hover_menu_open, self.channel_notify_menu_open, self.workspace_menu_open,
                    self.composer_preview_mode, self.composer_emoji_open, self.composer_plus_menu_open, self.composer_drag_hover, self.typing_indicator,
                    self.mention_picker_query, self.mention_picker_online_only, self.mention_picker_for_thread,
                    self.mention_picker_multi_select, self.mention_picker_selected_ids,
                    self.composer_mention_manual_open, self.thread_mention_manual_open,
                    self.show_scroll_to_bottom, self.unread_below_count, self.scroll_to_bottom_animate,
                    self.thread_show_scroll_to_bottom, self.thread_unread_below_count,
                    self.thread_scroll_to_message_request, self.thread_scroll_to_bottom_animate,
                );
                self.channels.with_untracked(|list| {
                    if let Some(ch) = list.iter().find(|c| c.id == channel_id) {
                        ch_found = true;
                        ch_last_seq = ch.last_seq;
                        ch_cleared = ch.cleared_before_seq;
                        ch_pinned = ch.pinned_count;
                        if ch.unread_count > 0 && ch.last_read_seq < ch.last_seq {
                            prev_read_seq = ch.last_read_seq;
                            had_unread = true;
                        }
                    }
                });
                let first_unread = (!for_jump && had_unread).then(|| self.messages.with_untracked(|all| {
                    all.iter().filter(|m| m.channel_id == channel_id && m.parent_id.is_none() && m.seq > prev_read_seq).min_by_key(|m| m.seq).map(|m| m.id)
                }));
                let first_unread_id = first_unread.flatten();
                let should_mark_read = ch_found
                    && !for_jump
                    && (user_initiated
                        || !self.viewport_flags_memo.get_untracked().is_compact_shell
                        || self.mobile_chat_open.get_untracked());
                if should_mark_read {
                    // Persist read cursor through `mark_channel_read_live` instead of only
                    // mutating `ch.last_read_seq = ch.last_seq` locally, so `PUT /read` is
                    // dispatched with the true `prev_read_seq` and unread counts never resurrect.
                    crate::live_api_ext::mark_channel_read_live(self, channel_id);
                }
                let has_ram_msgs = self.messages.with_untracked(|ms| {
                    ms.iter().any(|m| {
                        m.channel_id == channel_id && m.parent_id.is_none() && !m.pending_outbox
                    })
                });
                self.first_unread_message_id.set(first_unread_id);
                self.pending_unread_read_seq.set(
                    (!for_jump && had_unread && first_unread_id.is_none())
                        .then_some((channel_id, prev_read_seq)),
                );
                if self.is_live_connected_untracked() && !channel_id.is_nil() {
                    let known_empty = ch_found
                        && (ch_last_seq == 0 || ch_cleared >= ch_last_seq)
                        && ch_pinned == 0;
                    self.history_loading.set(!known_empty && !has_ram_msgs);
                }
                if had_unread || for_jump {
                    self.channel_scroll_anchors.update(|m| {
                        m.remove(&channel_id);
                    });
                }
                if prev_cid != channel_id || !self.mobile_chat_open.get_untracked() {
                    self.channel_open_seq.set(self.channel_open_seq.get_untracked().wrapping_add(1));
                }
                self.retain_recent_channels_in_memory(channel_id);
            });
            if self.is_live_connected_untracked() && !channel_id.is_nil() {
                crate::local_cache::hydrate_cached_channel_messages(self, channel_id);
                self.pinned_loading.set(false);
                self.history_load_error.set(false);
                if ch_found && ch_last_seq == 0 && ch_pinned == 0 {
                    self.has_more_history.set(false);
                    self.history_more_confirmed.set(true);
                    self.pinned_fetch_seq.set(self.pinned_fetch_seq.get_untracked().wrapping_add(1));
                    if !self.pinned_items.with_untracked(Vec::is_empty) { self.pinned_items.set(Vec::new()); }
                    if !self.pinned_meta.with_untracked(HashMap::is_empty) { self.pinned_meta.set(HashMap::new()); }
                } else {
                    let cached_starts_at_beginning = !for_jump
                        && self.messages.with_untracked(|ms| {
                            ms.iter()
                                .filter(|m| {
                                    m.channel_id == channel_id
                                        && m.parent_id.is_none()
                                        && !m.pending_outbox
                                        && m.seq > 0
                                })
                                .map(|m| m.seq)
                                .min()
                                == Some(1)
                        });
                    if cached_starts_at_beginning {
                        self.has_more_history.set(false);
                        self.history_more_confirmed.set(true);
                    } else {
                        // Reset stale `has_more_history = false` carried over from a small previous
                        // channel so jumps or upward scroll never abort before fresh history arrives,
                        // while holding `history_more_confirmed = false` until the server confirms
                        // so small channels never flash a premature "Load older messages" pill.
                        self.has_more_history.set(true);
                        self.history_more_confirmed.set(false);
                    }
                    live_api::fetch_channel_messages(
                        self,
                        channel_id,
                        (!for_jump && had_unread).then_some(prev_read_seq),
                    );
                    if ch_pinned > 0 { crate::live_api_ext::fetch_channel_pinned(self, channel_id); }
                    else {
                        self.pinned_fetch_seq.set(self.pinned_fetch_seq.get_untracked().wrapping_add(1));
                        if !self.pinned_items.with_untracked(Vec::is_empty) { self.pinned_items.set(Vec::new()); }
                        if !self.pinned_meta.with_untracked(HashMap::is_empty) { self.pinned_meta.set(HashMap::new()); }
                    }
                }
            }
        }
        fn find_message_edit_snapshot_untracked(self, msg_id: Uuid) -> Option<MessageEditSnapshot> {
            let from_sig = |sig: Signal<Vec<ChatMessageItem>>| {
                sig.with_untracked(|list| {
                    list.iter().find(|m| m.id == msg_id).map(|m| MessageEditSnapshot {
                        body: m.body.clone(),
                        edited: m.edited,
                        edited_at: m.edited_at,
                    })
                })
            };
            from_sig(self.messages)
                .or_else(|| from_sig(self.threads_list))
                .or_else(|| from_sig(self.saved_items))
                .or_else(|| from_sig(self.later_items))
                .or_else(|| from_sig(self.mentions_list))
                .or_else(|| from_sig(self.pinned_items))
        }
        fn apply_local_message_edit(self, msg_id: Uuid, body: String) {
            if self.is_live_restoring_untracked() {
                self.toast_restoring_or_offline();
                return;
            }
            let optimistic_edited_at = Some(Utc::now());
            let mut prev_state: Option<MessageEditSnapshot> = None;
            let mut snap = None;
            update_vec_item(self.messages, |m| m.id == msg_id, |m| {
                prev_state = Some(MessageEditSnapshot {
                    body: m.body.clone(),
                    edited: m.edited,
                    edited_at: m.edited_at,
                });
                m.body = body.clone();
                m.edited = true;
                m.edited_at = optimistic_edited_at;
                snap = Some(m.clone());
            });
            if let Some(s) = snap {
                self.sync_message_updated_in_secondary_lists(&s);
            } else {
                for sig in [
                    self.saved_items,
                    self.later_items,
                    self.mentions_list,
                    self.threads_list,
                    self.pinned_items,
                ] {
                    update_vec_item(sig, |m| m.id == msg_id, |m| {
                        if prev_state.is_none() {
                            prev_state = Some(MessageEditSnapshot {
                                body: m.body.clone(),
                                edited: m.edited,
                                edited_at: m.edited_at,
                            });
                        }
                        m.body = body.clone();
                        m.edited = true;
                        m.edited_at = optimistic_edited_at;
                    });
                }
            }
            if self.is_live_connected_untracked() {
                let edit_ver = self.begin_message_edit_version(msg_id, prev_state.clone());
                live_api::edit_live_message(self, msg_id, body, prev_state, edit_ver);
            }
        }
        pub(crate) fn begin_message_edit_version(
            self,
            msg_id: Uuid,
            prev_state: Option<MessageEditSnapshot>,
        ) -> u64 {
            // Store-wide monotonic sequence eliminates ABA reuse if a message's entry is
            // cleaned up after an edit completes and a stale older edit arrives later.
            let next_ver = self.message_edit_seq.with(|seq| {
                *seq = seq.wrapping_add(1).max(1);
                *seq
            });
            if let Some(prev_snap) = prev_state {
                // Anchor the new batch's baseline floor at `next_ver - 1` so any stale edit
                // response from a previously completed batch (`ver < next_ver`) cannot regress
                // or overwrite this batch's confirmed rollback baseline.
                let baseline_floor = next_ver.saturating_sub(1);
                self.message_edit_confirmed_base.with(|m| {
                    m.entry(msg_id)
                        .or_insert((baseline_floor, prev_snap, false));
                });
            }
            self.message_edit_versions.with(|m| {
                m.insert(msg_id, next_ver);
            });
            next_ver
        }
        pub(crate) fn confirm_message_edit_version(
            self,
            msg_id: Uuid,
            edit_ver: u64,
            confirmed_body: String,
            confirmed_edited: bool,
            confirmed_edited_at: Option<DateTime<Utc>>,
        ) -> bool {
            let confirmed_snap = MessageEditSnapshot {
                body: confirmed_body,
                edited: confirmed_edited,
                edited_at: confirmed_edited_at,
            };
            let latest = self
                .message_edit_versions
                .with(|m| m.get(&msg_id).copied());
            if latest == Some(edit_ver) {
                self.message_edit_last_confirmed_ver.with(|m| {
                    let e = m.entry(msg_id).or_insert(0);
                    *e = (*e).max(edit_ver);
                });
                self.message_edit_confirmed_base.with(|m| {
                    m.remove(&msg_id);
                });
                self.message_edit_versions.with(|m| {
                    m.remove(&msg_id);
                });
                if self.find_message_edit_snapshot_untracked(msg_id).as_ref()
                    != Some(&confirmed_snap)
                {
                    self.rollback_local_message_edit(msg_id, confirmed_snap);
                }
                return true;
            }
            if latest.is_some_and(|l| edit_ver < l) {
                // An earlier edit committed while a newer edit is still in flight: advance
                // the confirmed rollback baseline monotonically so a later failure rolls back
                // to the server-persisted body rather than a stale pre-edit snapshot.
                let advanced = self.message_edit_confirmed_base.with(|m| {
                    if let Some(entry) = m.get_mut(&msg_id)
                        && entry.0 < edit_ver
                    {
                        *entry = (edit_ver, confirmed_snap, true);
                        return true;
                    }
                    false
                });
                if advanced {
                    self.message_edit_last_confirmed_ver.with(|m| {
                        let e = m.entry(msg_id).or_insert(0);
                        *e = (*e).max(edit_ver);
                    });
                }
                return advanced;
            }
            if latest.is_none() {
                // A newer edit rolled back and cleared `message_edit_versions`, and now an
                // earlier edit's HTTP 200 arrives with the server-committed body. Apply it only
                // if `edit_ver` is strictly newer than the last confirmed edit for this message
                // (preserving monotonic ABA protection against stale older edits).
                let last_confirmed = self
                    .message_edit_last_confirmed_ver
                    .with(|m| m.get(&msg_id).copied().unwrap_or(0));
                if edit_ver > last_confirmed {
                    self.message_edit_last_confirmed_ver.with(|m| {
                        m.insert(msg_id, edit_ver);
                    });
                    if self.find_message_edit_snapshot_untracked(msg_id).as_ref()
                        != Some(&confirmed_snap)
                    {
                        self.rollback_local_message_edit(msg_id, confirmed_snap);
                    }
                    return true;
                }
            }
            false
        }
        pub(crate) fn rollback_local_message_edit_if_latest(
            self,
            msg_id: Uuid,
            edit_ver: u64,
            fallback_prev: Option<MessageEditSnapshot>,
        ) -> bool {
            let is_latest = self
                .message_edit_versions
                .with(|m| m.get(&msg_id).copied() == Some(edit_ver));
            if !is_latest {
                return false;
            }
            self.message_edit_versions.with(|m| {
                m.remove(&msg_id);
            });
            let base = self
                .message_edit_confirmed_base
                .with(|m| m.remove(&msg_id).map(|(_, snap, _)| snap))
                .or(fallback_prev);
            if let Some(prev) = base {
                self.rollback_local_message_edit(msg_id, prev);
            }
            true
        }
        pub(crate) fn rollback_local_message_edit(self, msg_id: Uuid, prev: MessageEditSnapshot) {
            crate::message_stream::prewarm_markdown_draft(self, &prev.body);
            let mut snap = None;
            update_vec_item(self.messages, |m| m.id == msg_id, |m| {
                m.body = prev.body.clone();
                m.edited = prev.edited;
                m.edited_at = prev.edited_at;
                snap = Some(m.clone());
            });
            if let Some(s) = snap {
                self.sync_message_updated_in_secondary_lists(&s);
            } else {
                for sig in [
                    self.saved_items,
                    self.later_items,
                    self.mentions_list,
                    self.threads_list,
                    self.pinned_items,
                ] {
                    update_vec_item(sig, |m| m.id == msg_id, |m| {
                        m.body = prev.body.clone();
                        m.edited = prev.edited;
                        m.edited_at = prev.edited_at;
                    });
                }
            }
        }
        pub fn edit_message_body(self, msg_id: Uuid, body: String) {
            crate::message_stream::prewarm_markdown_draft(self, &body);
            self.apply_local_message_edit(msg_id, body);
        }
        fn append_member_mention_plain(cur: &str, display_name: &str) -> String {
            let mut base = cur;
            if base.ends_with('@') {
                let before_at = &base[..base.len() - 1];
                let valid_boundary = before_at
                    .chars()
                    .next_back()
                    .is_none_or(|c| c.is_whitespace() || matches!(c, '(' | '[' | ',' | '\u{FF0C}'));
                if valid_boundary {
                    base = before_at;
                }
            }
            let safe_name = crate::composer::escape_markdown_mention_label(display_name);
            let needs_space = base
                .chars()
                .next_back()
                .is_some_and(|c| !c.is_whitespace() && !matches!(c, '(' | '[' | ',' | '\u{FF0C}'));
            if needs_space {
                format!("{base} @{safe_name} ")
            } else {
                format!("{base}@{safe_name} ")
            }
        }
        pub fn mention_member_in_composer(self, user_id: Uuid, display_name: String) {
            let trimmed = display_name.trim().to_string();
            if trimmed.is_empty() {
                self.overlay.set(None);
                return;
            }
            let in_thread = self.right_panel.get_untracked() == RightPanel::Thread
                && self.active_thread_root_id.get_untracked().is_some()
                && !self.settings_open.get_untracked()
                && self.rail_view.get_untracked() == RailView::Home;
            if in_thread {
                let cur = self.thread_reply_draft.get_untracked();
                let next = Self::append_member_mention_plain(&cur, &trimmed);
                batch(|| {
                    self.overlay.set(None);
                    self.thread_reply_draft.set(next);
                });
                return;
            }

            let vp = self.viewport.get_untracked();
            let compact = self.viewport_flags_memo.get_untracked().is_compact_shell;
            let was_right_open = self.right_panel.get_untracked() != RightPanel::None;
            let was_settings = self.settings_open.get_untracked();
            let was_rail = self.rail_view.get_untracked() != RailView::Home;
            let was_mobile_hub = compact && !self.mobile_chat_open.get_untracked();
            let popped_mobile_route =
                compact && (was_right_open || was_settings || was_rail || was_mobile_hub);

            let fallback_cid = self.active_channel_id.get_untracked().is_nil().then(|| {
                self.channels.with_untracked(|chs| {
                    chs.iter()
                        .find(|c| c.is_default)
                        .or_else(|| chs.first())
                        .map(|c| c.id)
                })
            }).flatten();

            batch(|| {
                self.overlay.set(None);
                if was_settings {
                    self.close_settings();
                }
                if was_rail {
                    self.dismiss_workspace_app_transient_overlays(true);
                    self.rail_view.set(RailView::Home);
                }
                if compact && was_right_open {
                    self.right_panel.set(RightPanel::None);
                self.pad_sidebar_drawer_open.set(false);
                }
                if let Some(cid) = fallback_cid {
                    self.select_channel_auto(cid);
                }
                if compact {
                    self.mobile_chat_open.set(true);
                }
                if self.composer_preview_mode.get_untracked() {
                    self.composer_preview_mode.set(false);
                }
            });

            if !self.dispatch_composer_editor_action(ComposerEditorAction::InsertMemberMention {
                user_id,
                display_name: trimmed.clone(),
                focus: !popped_mobile_route,
            }) {
                self.insert_member_mention_into_draft(user_id, &trimmed);
            }

            if popped_mobile_route {
                let delay_ms = if vp.reduce_motion { 0 } else { 220 };
                let s = self;
                crate::live_api::spawn_app(async move {
                    if delay_ms > 0 {
                        nsh_core::prelude::timer(std::time::Duration::from_millis(delay_ms)).await;
                    }
                    if s.mobile_chat_open.get_untracked()
                        && s.right_panel.get_untracked() == RightPanel::None
                        && s.overlay.get_untracked().is_none()
                        && !s.settings_open.get_untracked()
                    {
                        let _ = s.dispatch_composer_editor_action(ComposerEditorAction::Focus);
                    }
                });
            }
        }
        fn insert_member_mention_into_draft(self, user_id: Uuid, display_name: &str) {
            let cur = self.composer_draft.get_untracked();
            let total_u16 = cur.encode_utf16().count();
            let (raw_s, raw_e) = self.composer_selection.get_untracked();
            let (sel_s, sel_e) = if raw_s <= raw_e { (raw_s, raw_e) } else { (raw_e, raw_s) };
            let (sel_s, sel_e) = if sel_s == 0 && sel_e == 0 && !cur.is_empty() {
                (total_u16, total_u16)
            } else {
                (sel_s.min(total_u16), sel_e.min(total_u16))
            };
            let mut byte_s = crate::composer::utf16_to_byte_offset(&cur, sel_s);
            let byte_e = crate::composer::utf16_to_byte_offset(&cur, sel_e);
            if cur[..byte_s].ends_with('@') {
                let before_at = &cur[..byte_s - 1];
                let valid_boundary = before_at
                    .chars()
                    .next_back()
                    .is_none_or(|c| c.is_whitespace() || matches!(c, '(' | '[' | ',' | '\u{FF0C}'));
                if valid_boundary {
                    byte_s -= 1;
                }
            }
            let needs_space = cur[..byte_s]
                .chars()
                .next_back()
                .is_some_and(|c| !c.is_whitespace() && !matches!(c, '(' | '[' | ',' | '\u{FF0C}'));
            let prefix = if needs_space { " " } else { "" };
            let token = format!("@{}", crate::composer::escape_markdown_mention_label(display_name));
            let inserted = format!("{prefix}{token} ");
            let next = format!("{}{inserted}{}", &cur[..byte_s], &cur[byte_e..]);
            let mention_start_u16 = cur[..byte_s].encode_utf16().count() + prefix.encode_utf16().count();
            let mention_len_u16 = token.encode_utf16().count();
            let caret_u16 = cur[..byte_s].encode_utf16().count() + inserted.encode_utf16().count();

            self.composer_mentions.update(|ms| {
                if !ms.is_empty() {
                    crate::composer::reconcile_draft_mentions_for_edit(&cur, &next, ms);
                }
                let end_u16 = mention_start_u16 + mention_len_u16;
                if crate::composer::is_valid_mention_at(&next, mention_start_u16, display_name)
                    && !ms.iter().any(|m| {
                        let cs = m.start.0 as usize;
                        let ce = cs.saturating_add(m.length.0 as usize);
                        mention_start_u16 < ce && end_u16 > cs
                    })
                {
                    ms.push(DraftMention {
                        user_id,
                        display_name: display_name.to_string(),
                        start: oarchat_protocol::Utf16Offset(mention_start_u16 as u32),
                        length: oarchat_protocol::Utf16Offset(mention_len_u16 as u32),
                    });
                    ms.sort_by_key(|m| m.start.0);
                }
            });
            if self.editing_message_id.get_untracked().is_none() {
                self.draft_dirty.replace(true);
                let ch_id = self.active_channel_id.get_untracked();
                if !ch_id.is_nil() {
                    self.known_nonempty_draft_channels.with(|s| {
                        s.insert(ch_id);
                    });
                    self.sync_channel_draft_preview(ch_id, &next, Utc::now());
                    let mentions = self.composer_mentions.get_untracked();
                    if !self.local_demo_active.get_untracked() {
                        crate::local_cache::persist_local_draft(
                            ch_id,
                            next.clone(),
                            mentions.clone(),
                        );
                    }
                    if self.is_live_connected_untracked() {
                        crate::live_api_ext::save_live_draft(self, ch_id, next.clone(), mentions);
                    }
                }
            }
            batch(|| {
                self.composer_draft.set(next);
                self.composer_selection.set((caret_u16, caret_u16));
            });
        }
        pub fn quote_excerpt_into_composer(self, excerpt: &str) {
            let trimmed = excerpt.trim();
            if trimmed.is_empty() { return; }
            let quoted: String = trimmed
                .lines()
                .map(|l| format!("> {l}"))
                .collect::<Vec<_>>()
                .join("\n");
            let cur = self.composer_draft.get_untracked();
            let next = if cur.trim().is_empty() {
                format!("{quoted}\n\n")
            } else if cur.ends_with('\n') {
                format!("{cur}\n{quoted}\n\n")
            } else {
                format!("{cur}\n\n{quoted}\n\n")
            };
            let end_u16 = next.encode_utf16().count();
            if cur != next && !self.composer_mentions.with_untracked(Vec::is_empty) {
                self.composer_mentions.update(|ms| {
                    crate::composer::reconcile_draft_mentions_for_edit(&cur, &next, ms);
                });
            }
            if self.editing_message_id.get_untracked().is_none() {
                self.draft_dirty.replace(true);
                let ch_id = self.active_channel_id.get_untracked();
                if !ch_id.is_nil() {
                    self.known_nonempty_draft_channels.with(|s| {
                        s.insert(ch_id);
                    });
                    self.sync_channel_draft_preview(ch_id, &next, Utc::now());
                    let mentions = self.composer_mentions.get_untracked();
                    if !self.local_demo_active.get_untracked() {
                        crate::local_cache::persist_local_draft(
                            ch_id,
                            next.clone(),
                            mentions.clone(),
                        );
                    }
                    if self.is_live_connected_untracked() {
                        crate::live_api_ext::save_live_draft(self, ch_id, next.clone(), mentions);
                    }
                }
            }
            batch(|| {
                self.composer_draft.set(next);
                self.composer_selection.set((end_u16, end_u16));
            });
            let _ = self.dispatch_composer_editor_action(ComposerEditorAction::Focus);
        }
        pub fn quote_excerpt_into_thread_composer(self, excerpt: &str) {
            let trimmed = excerpt.trim();
            if trimmed.is_empty() { return; }
            let quoted: String = trimmed
                .lines()
                .map(|l| format!("> {l}"))
                .collect::<Vec<_>>()
                .join("\n");
            let cur = self.thread_reply_draft.get_untracked();
            let next = if cur.trim().is_empty() {
                format!("{quoted}\n\n")
            } else if cur.ends_with('\n') {
                format!("{cur}\n{quoted}\n\n")
            } else {
                format!("{cur}\n\n{quoted}\n\n")
            };
            self.thread_reply_draft.set(next);
        }
        pub(crate) fn append_body_mention_ids(self, body: &str, mention_ids: &mut Vec<Uuid>) {
            if !body.contains('@') {
                return;
            }
            self.mention_names_memo.with_untracked(|idx| {
                for (at_pos, _) in body.match_indices('@') {
                    let preceded_by_word = body[..at_pos]
                        .chars()
                        .next_back()
                        .is_some_and(|c| c.is_ascii_alphanumeric() || c == '_' || c == '.');
                    if preceded_by_word {
                        continue;
                    }
                    if let Some((_, uid)) = idx.match_prefix(&body[at_pos + 1..])
                        && !mention_ids.contains(&uid)
                    {
                        mention_ids.push(uid);
                    }
                }
            });
        }
        pub(crate) fn clear_main_composer_draft_after_submit(self, ch_id: Uuid) {
            let had_draft = self.known_nonempty_draft_channels.with(|s| s.remove(&ch_id));
            self.draft_dirty.replace(false);
            batch(|| {
                self.composer_draft.set(String::new());
                self.composer_selection.set((0, 0));
                self.composer_mentions.set(Vec::new());
                self.composer_preview_mode.set(false);
                self.composer_emoji_open.set(false);
                self.composer_schedule_menu_open.set(false);
                self.sync_channel_draft_preview(ch_id, "", Utc::now());
            });
            if had_draft {
                if !self.local_demo_active.get_untracked() {
                    crate::local_cache::persist_local_draft(ch_id, String::new(), Vec::new());
                }
                if self.is_live_connected_untracked() {
                    crate::live_api_ext::save_live_draft(self, ch_id, String::new(), Vec::new());
                }
            }
        }
        pub fn try_send_composer(self, force_commit_ime: bool) -> bool {
            if self.composer_composing.get() {
                if force_commit_ime { self.composer_composing.set(false); } else { return false; }
            }
            let raw = self.composer_draft.get();
            let body = oarchat_markdown::close_unclosed_code_block_if_needed(raw.trim());
            let max_chars = self.effective_max_message_chars_untracked();
            if body.chars().count() > max_chars {
                let max_s = format_grouped_usize(max_chars);
                self.show_toast(
                    self.tr_args("composerOverLimitToast", &[("max", &max_s)]),
                    OpsToastTone::Warning,
                );
                return false;
            }
            if let Some(edit_id) = self.editing_message_id.get_untracked() {
                if body.is_empty() { return false; }
                let orig_raw = self.find_message_body_untracked(edit_id)
                    .unwrap_or_else(|| self.editing_original_body.get_untracked());
                let orig_norm = oarchat_markdown::close_unclosed_code_block_if_needed(orig_raw.trim());
                if body == orig_norm {
                    self.cancel_editing_in_composer();
                    return true;
                }
                if self.is_live_restoring_untracked() {
                    self.toast_restoring_or_offline();
                    return false;
                }
                crate::message_stream::prewarm_markdown_draft(self, &body);
                self.cancel_editing_in_composer();
                self.apply_local_message_edit(edit_id, body);
                return true;
            }
            if self.has_active_uploads_untracked(ComposerScope::Main) {
                self.show_uploading_wait_toast();
                return false;
            }
            let has_stashed =
                crate::media_staging::stashed_media_count_untracked(self, ComposerScope::Main) > 0;
            let attachments = self.pending_attachments.get();
            if body.is_empty() && attachments.is_empty() && !has_stashed { return false; }
            if self.is_live_restoring_untracked() {
                self.toast_restoring_or_offline();
                return false;
            }
            if has_stashed {
                if self.live_mode.get_untracked() && !self.is_live_connected_untracked() {
                    self.show_toast(self.tr("toastCannotUploadOffline"), OpsToastTone::Warning);
                    return false;
                }
                if crate::media_staging::try_commit_stashed_media_for_scope(self, ComposerScope::Main)
                {
                    return true;
                }
            }
            if !body.is_empty() {
                crate::message_stream::prewarm_markdown_draft(self, &body);
            }
            let ch_id = self.active_channel_id.get_untracked();
            if ch_id.is_nil() { return false; }
            if attachments.is_empty()
                && crate::integrations_api::try_execute_composer_slash_command(self, ch_id, None, &body)
            {
                self.clear_main_composer_draft_after_submit(ch_id);
                return true;
            }
            let reply_quote = self.reply_targets.with_untracked(|m| m.get(&ch_id).cloned());
            let reply_to_id = reply_quote.as_ref().map(|q| q.message_id);
            let had_reply_target = reply_quote.is_some();
            let optimistic_id = Uuid::new_v4();
            let mut mention_ids = validate_draft_mentions(&raw, &self.composer_mentions.get_untracked());
            self.append_body_mention_ids(&body, &mut mention_ids);
            let att_reqs: Vec<AttachmentRequest> = attachments.iter().map(|a| AttachmentRequest {
                file_id: a.id, name: a.name.clone(), mime: a.mime.clone(), size: a.size_bytes as i64,
            }).collect();
            let (now, is_live) = (self.monotonic_optimistic_now(ch_id), self.is_live_connected_untracked());
            if is_live {
                self.begin_pending_outbox_grace(optimistic_id);
            }
            let mut msg = ChatMessageItem {
                client_key: Some(optimistic_id),
                sender_title: self.normalized_user_title_untracked(),
                sender_avatar_url: self.current_user_avatar_url.get_untracked(),
                reply_to: reply_quote, pending_outbox: is_live, attachments,
                ..ChatMessageItem::new_base(optimistic_id, ch_id, self.current_user_id.get_untracked(), self.current_user_name.get_untracked(), body.clone(), now, self.format_date_group(now))
            };
            let sent_att_kind = Self::channel_attachment_kind(&msg.attachments);
            let sent_att_cnt = msg.attachments.len() as u32;
            let sent_sender_id = msg.sender_id;
            let sent_sender_name = msg.sender_name.clone();
            let sent_body_preview = body.clone();
            let had_draft = self.known_nonempty_draft_channels.with(|s| s.remove(&ch_id));
            self.draft_dirty.replace(false);
            let scrolled_up = self.show_scroll_to_bottom.get_untracked()
                || self.unread_below_count.get_untracked() > 0
                || self.first_unread_message_id.get_untracked().is_some()
                || self.scroll_to_message_request.get_untracked().is_some()
                || self
                    .channel_scroll_anchors
                    .with_untracked(|m| m.contains_key(&ch_id));
            let prev_ch_preview = self.channels.with_untracked(|chs| {
                chs.iter()
                    .find(|c| c.id == ch_id)
                    .map(|ch| (ch.last_message_at, ch.last_message_preview.clone()))
            });
            self.release_upload_item_previews(ComposerScope::Main, true);
            batch(|| {
                if had_reply_target {
                    self.reply_targets.update(|m| {
                        m.remove(&ch_id);
                    });
                }
                let mut sent_seq = 0i64;
                self.messages.update(|all| {
                    if !msg.pending_outbox {
                        msg.seq = next_local_channel_seq(all, ch_id);
                    }
                    sent_seq = msg.seq;
                    insert_message_sorted(all, msg);
                });
                update_vec_item(self.channels, |c| c.id == ch_id, |ch| {
                    if sent_seq > ch.last_seq {
                        ch.last_seq = sent_seq;
                    }
                    ch.last_message_at = Some(now);
                    ch.last_message_preview = Some(ChannelLastMessagePreviewItem {
                        seq: sent_seq.max(ch.last_seq),
                        sender_id: sent_sender_id,
                        sender_name: sent_sender_name.clone(),
                        text: sent_body_preview.clone(),
                        attachment_kind: sent_att_kind.clone(),
                        attachment_count: sent_att_cnt,
                    });
                });
                self.sync_channel_draft_preview(ch_id, "", now);
                if !att_reqs.is_empty() && !self.instant_reused_file_ids.with_untracked(HashSet::is_empty) {
                    self.instant_reused_file_ids.update(|s| {
                        for req in &att_reqs {
                            s.remove(&req.file_id);
                        }
                    });
                }
                set_defaults!(self.composer_draft, self.composer_mentions, self.composer_selection, self.composer_preview_mode, self.composer_emoji_open, self.composer_plus_menu_open, self.composer_drag_hover, self.pending_attachments, self.upload_items, self.composer_large_paste, self.composer_expanded, self.composer_auto_convert_undo, self.composer_mention_manual_open, self.mention_picker_query, self.mention_picker_online_only, self.mention_picker_multi_select, self.mention_picker_selected_ids);
                self.unread_below_count.set(0);
                self.first_unread_message_id.set(None);
                self.pending_unread_read_seq.set(None);
                self.show_scroll_to_bottom.set(false);
                self.scroll_to_message_request.set(None);
                self.jump_context_loading.set(None);
                self.invalidate_jump_context_requests();
                let had_gap = self.channel_has_newer_gap.get_untracked() == Some(ch_id);
                if had_gap {
                    self.channel_has_newer_gap.set(None);
                }
                self.channel_scroll_anchors.update(|m| {
                    m.remove(&ch_id);
                });
                self.channel_send_seq
                    .set(self.channel_send_seq.get_untracked().wrapping_add(1));
                self.scroll_to_bottom_animate.set(scrolled_up);
                self.scroll_to_bottom_seq
                    .set(self.scroll_to_bottom_seq.get_untracked().wrapping_add(1));
                crate::live_api_ext::mark_channel_read_live(self, ch_id);
                if had_gap && is_live {
                    live_api::fetch_channel_messages(self, ch_id, None);
                }
            });
            // Persist to durable Outbox BEFORE clearing the draft so a crash or app exit
            // while the HTTP POST is in flight can never lose the message.
            if is_live {
                crate::local_cache::enqueue_outbox_entry(
                    self.current_user_id.get_untracked(),
                    optimistic_id,
                    ch_id,
                    None,
                    body.clone(),
                    att_reqs.clone(),
                    mention_ids.clone(),
                    reply_to_id,
                );
            }
            if had_draft && !self.local_demo_active.get_untracked() {
                crate::local_cache::persist_local_draft(ch_id, String::new(), Vec::new());
            }
            if is_live {
                if had_draft { crate::live_api_ext::save_live_draft(self, ch_id, String::new(), Vec::new()); }
                live_api::send_live_message_with_prev_preview(
                    self,
                    ch_id,
                    optimistic_id,
                    body,
                    att_reqs,
                    mention_ids,
                    reply_to_id,
                    prev_ch_preview.map(|(at, pv)| (now, at, pv)),
                );
            }
            self.trigger_haptic(nsh_core::Haptic::Impact(nsh_core::HapticImpact::Light));
            true
        }
        pub fn try_send_composer_split(self) -> usize {
            if self.editing_message_id.get_untracked().is_some() {
                return 0;
            }
            if self.has_active_uploads_untracked(ComposerScope::Main) {
                self.show_uploading_wait_toast();
                return 0;
            }
            if self.is_live_restoring_untracked() {
                self.toast_restoring_or_offline();
                return 0;
            }
            let has_stashed =
                crate::media_staging::stashed_media_count_untracked(self, ComposerScope::Main) > 0;
            if has_stashed {
                if self.live_mode.get_untracked() && !self.is_live_connected_untracked() {
                    self.show_toast(self.tr("toastCannotUploadOffline"), OpsToastTone::Warning);
                    return 0;
                }
                if crate::media_staging::try_commit_stashed_media_for_scope(self, ComposerScope::Main)
                {
                    return 0;
                }
            }
            let ch_id = self.active_channel_id.get_untracked();
            if ch_id.is_nil() {
                return 0;
            }
            let raw = self.composer_draft.get_untracked();
            let max_chars = self.effective_max_message_chars_untracked();
            let chunk_budget = max_chars.saturating_sub(8).max(1);
            let chunks = split_long_message_chunks(raw.trim(), chunk_budget);
            if chunks.is_empty() {
                return 0;
            }
            if chunks.len() == 1 {
                return usize::from(self.try_send_composer(true));
            }
            let attachments = self.pending_attachments.get_untracked();
            let reply_quote = self.reply_targets.with_untracked(|m| m.get(&ch_id).cloned());
            let had_reply_target = reply_quote.is_some();
            let had_draft = self.known_nonempty_draft_channels.with(|s| s.remove(&ch_id));
            self.draft_dirty.replace(false);
            let scrolled_up = self.show_scroll_to_bottom.get_untracked()
                || self.unread_below_count.get_untracked() > 0
                || self.first_unread_message_id.get_untracked().is_some()
                || self.scroll_to_message_request.get_untracked().is_some()
                || self.channel_scroll_anchors.with_untracked(|m| m.contains_key(&ch_id));
            let prev_ch_preview = self.channels.with_untracked(|chs| {
                chs.iter()
                    .find(|c| c.id == ch_id)
                    .map(|ch| (ch.last_message_at, ch.last_message_preview.clone()))
            });
            let (base_now, is_live) = (self.monotonic_optimistic_now(ch_id), self.is_live_connected_untracked());
            let total = chunks.len();
            type ChunkDispatchJob = (
                Uuid,
                String,
                Vec<AttachmentRequest>,
                Vec<Uuid>,
                Option<Uuid>,
                DateTime<Utc>,
            );
            let mut dispatch_jobs: Vec<ChunkDispatchJob> = Vec::with_capacity(total);
            let mut optimistic_msgs: Vec<ChatMessageItem> = Vec::with_capacity(total);
            let mut all_att_reqs: Vec<AttachmentRequest> = Vec::new();
            for (idx, chunk) in chunks.into_iter().enumerate() {
                let body = oarchat_markdown::close_unclosed_code_block_if_needed(chunk.trim());
                if body.is_empty() {
                    continue;
                }
                let ts = base_now + chrono::Duration::milliseconds(idx as i64);
                let optimistic_id = Uuid::new_v4();
                if is_live {
                    self.begin_pending_outbox_grace(optimistic_id);
                }
                let mut mention_ids = Vec::new();
                self.append_body_mention_ids(&body, &mut mention_ids);
                let chunk_reply = if idx == 0 { reply_quote.clone() } else { None };
                let reply_to_id = chunk_reply.as_ref().map(|q| q.message_id);
                let chunk_atts = if idx + 1 == total { attachments.clone() } else { Vec::new() };
                let att_reqs: Vec<AttachmentRequest> = chunk_atts
                    .iter()
                    .map(|a| AttachmentRequest {
                        file_id: a.id,
                        name: a.name.clone(),
                        mime: a.mime.clone(),
                        size: a.size_bytes as i64,
                    })
                    .collect();
                all_att_reqs.extend(att_reqs.iter().cloned());
                let msg = ChatMessageItem {
                    client_key: Some(optimistic_id),
                    sender_title: self.normalized_user_title_untracked(),
                    sender_avatar_url: self.current_user_avatar_url.get_untracked(),
                    reply_to: chunk_reply,
                    pending_outbox: is_live,
                    attachments: chunk_atts,
                    ..ChatMessageItem::new_base(
                        optimistic_id,
                        ch_id,
                        self.current_user_id.get_untracked(),
                        self.current_user_name.get_untracked(),
                        body.clone(),
                        ts,
                        self.format_date_group(ts),
                    )
                };
                optimistic_msgs.push(msg);
                dispatch_jobs.push((optimistic_id, body, att_reqs, mention_ids, reply_to_id, ts));
            }
            if optimistic_msgs.is_empty() {
                return 0;
            }
            let sent_count = optimistic_msgs.len();
            let last_preview_info = optimistic_msgs.last().map(|m| {
                (
                    m.created_at,
                    m.sender_id,
                    m.sender_name.clone(),
                    m.body.clone(),
                    Self::channel_attachment_kind(&m.attachments),
                    m.attachments.len() as u32,
                )
            });
            self.release_upload_item_previews(ComposerScope::Main, true);
            batch(|| {
                if had_reply_target {
                    self.reply_targets.update(|m| {
                        m.remove(&ch_id);
                    });
                }
                let mut last_seq = 0i64;
                self.messages.update(|all| {
                    for mut m in optimistic_msgs {
                        if !m.pending_outbox {
                            m.seq = next_local_channel_seq(all, ch_id);
                        }
                        last_seq = m.seq;
                        insert_message_sorted(all, m);
                    }
                });
                if let Some((last_ts, sid, sname, stext, sak, sac)) = last_preview_info {
                    update_vec_item(self.channels, |c| c.id == ch_id, |ch| {
                        if last_seq > ch.last_seq {
                            ch.last_seq = last_seq;
                        }
                        ch.last_message_at = Some(last_ts);
                        ch.last_message_preview = Some(ChannelLastMessagePreviewItem {
                            seq: last_seq.max(ch.last_seq),
                            sender_id: sid,
                            sender_name: sname.clone(),
                            text: stext.clone(),
                            attachment_kind: sak.clone(),
                            attachment_count: sac,
                        });
                    });
                    self.sync_channel_draft_preview(ch_id, "", last_ts);
                }
                if !all_att_reqs.is_empty() && !self.instant_reused_file_ids.with_untracked(HashSet::is_empty) {
                    self.instant_reused_file_ids.update(|s| {
                        for req in &all_att_reqs {
                            s.remove(&req.file_id);
                        }
                    });
                }
                set_defaults!(
                    self.composer_draft, self.composer_mentions, self.composer_selection,
                    self.composer_preview_mode, self.composer_emoji_open, self.composer_plus_menu_open,
                    self.composer_drag_hover, self.pending_attachments, self.upload_items,
                    self.composer_large_paste, self.composer_expanded, self.composer_auto_convert_undo,
                    self.composer_mention_manual_open, self.mention_picker_query,
                    self.mention_picker_online_only, self.mention_picker_multi_select,
                    self.mention_picker_selected_ids
                );
                self.unread_below_count.set(0);
                self.first_unread_message_id.set(None);
                self.pending_unread_read_seq.set(None);
                self.show_scroll_to_bottom.set(false);
                self.scroll_to_message_request.set(None);
                self.jump_context_loading.set(None);
                self.invalidate_jump_context_requests();
                let had_gap = self.channel_has_newer_gap.get_untracked() == Some(ch_id);
                if had_gap {
                    self.channel_has_newer_gap.set(None);
                }
                self.channel_scroll_anchors.update(|m| {
                    m.remove(&ch_id);
                });
                self.channel_send_seq.set(self.channel_send_seq.get_untracked().wrapping_add(1));
                self.scroll_to_bottom_animate.set(scrolled_up);
                self.scroll_to_bottom_seq.set(self.scroll_to_bottom_seq.get_untracked().wrapping_add(1));
                crate::live_api_ext::mark_channel_read_live(self, ch_id);
                if had_gap && is_live {
                    live_api::fetch_channel_messages(self, ch_id, None);
                }
            });
            if had_draft && !self.local_demo_active.get_untracked() {
                crate::local_cache::persist_local_draft(ch_id, String::new(), Vec::new());
            }
            if is_live {
                if had_draft {
                    crate::live_api_ext::save_live_draft(self, ch_id, String::new(), Vec::new());
                }
                for (i, (opt_id, body, att_reqs, mention_ids, reply_to_id, ts)) in
                    dispatch_jobs.into_iter().enumerate()
                {
                    crate::local_cache::enqueue_outbox_entry(
                        self.current_user_id.get_untracked(),
                        opt_id,
                        ch_id,
                        None,
                        body.clone(),
                        att_reqs.clone(),
                        mention_ids.clone(),
                        reply_to_id,
                    );
                    live_api::send_live_message_with_prev_preview(
                        self,
                        ch_id,
                        opt_id,
                        body,
                        att_reqs,
                        mention_ids,
                        reply_to_id,
                        if i == 0 {
                            prev_ch_preview.clone().map(|(at, pv)| (ts, at, pv))
                        } else {
                            None
                        },
                    );
                }
            }
            self.trigger_haptic(nsh_core::Haptic::Impact(nsh_core::HapticImpact::Light));
            let cnt_s = sent_count.to_string();
            self.show_toast(
                self.tr_args("composerSplitSentToast", &[("count", &cnt_s)]),
                OpsToastTone::Success,
            );
            sent_count
        }
        pub fn send_thread_reply(self) -> bool {
            let Some(root_id) = self.active_thread_root_id.get() else { return false };
            let raw = self.thread_reply_draft.get();
            let body = oarchat_markdown::close_unclosed_code_block_if_needed(raw.trim());
            let max_chars = self.effective_max_message_chars_untracked();
            if body.chars().count() > max_chars {
                let max_s = format_grouped_usize(max_chars);
                self.show_toast(
                    self.tr_args("composerOverLimitToast", &[("max", &max_s)]),
                    OpsToastTone::Warning,
                );
                return false;
            }
            if let Some(edit_id) = self.thread_editing_message_id.get_untracked() {
                if body.is_empty() { return false; }
                let orig_raw = self.find_message_body_untracked(edit_id)
                    .unwrap_or_else(|| self.thread_editing_original_body.get_untracked());
                let orig_norm = oarchat_markdown::close_unclosed_code_block_if_needed(orig_raw.trim());
                if body == orig_norm {
                    self.cancel_thread_editing();
                    return true;
                }
                if self.is_live_restoring_untracked() {
                    self.toast_restoring_or_offline();
                    return false;
                }
                crate::message_stream::prewarm_markdown_draft(self, &body);
                self.cancel_thread_editing();
                self.apply_local_message_edit(edit_id, body);
                return true;
            }
            if self.has_active_uploads_untracked(ComposerScope::Thread) {
                self.show_uploading_wait_toast();
                return false;
            }
            let has_stashed =
                crate::media_staging::stashed_media_count_untracked(self, ComposerScope::Thread)
                    > 0;
            let attachments = self.thread_pending_attachments.get();
            if body.is_empty() && attachments.is_empty() && !has_stashed { return false; }
            if self.is_live_restoring_untracked() {
                self.toast_restoring_or_offline();
                return false;
            }
            if has_stashed {
                if self.live_mode.get_untracked() && !self.is_live_connected_untracked() {
                    self.show_toast(self.tr("toastCannotUploadOffline"), OpsToastTone::Warning);
                    return false;
                }
                if crate::media_staging::try_commit_stashed_media_for_scope(
                    self,
                    ComposerScope::Thread,
                ) {
                    return true;
                }
            }
            if !body.is_empty() {
                crate::message_stream::prewarm_markdown_draft(self, &body);
            }
            let ch_id = self.messages.with_untracked(|all| all.iter().find(|m| m.id == root_id).map(|m| m.channel_id))
                .or_else(|| self.threads_list.with_untracked(|tl| tl.iter().find(|m| m.id == root_id).map(|m| m.channel_id)))
                .unwrap_or_else(|| self.active_channel_id.get_untracked());
            if attachments.is_empty()
                && body.starts_with('/')
                && crate::integrations_api::try_execute_composer_slash_command(
                    self,
                    ch_id,
                    Some(root_id),
                    &body,
                )
            {
                self.thread_reply_draft.set(String::new());
                self.trigger_haptic(nsh_core::Haptic::Impact(nsh_core::HapticImpact::Light));
                return true;
            }
            let mut mention_ids = Vec::new();
            self.append_body_mention_ids(&body, &mut mention_ids);
            let att_reqs: Vec<AttachmentRequest> = attachments.iter().map(|a| AttachmentRequest {
                file_id: a.id, name: a.name.clone(), mime: a.mime.clone(), size: a.size_bytes as i64,
            }).collect();
            let att_kind = attachments.first().map(|a| {
                if crate::attachments::is_raster_image_attachment(&a.name, &a.mime) {
                    "image".to_string()
                } else {
                    "file".to_string()
                }
            });
            let (optimistic_id, now, is_live) = (Uuid::new_v4(), self.monotonic_optimistic_now(ch_id), self.is_live_connected_untracked());
            if is_live {
                self.begin_pending_outbox_grace(optimistic_id);
            }
            let mut reply = ChatMessageItem {
                client_key: Some(optimistic_id),
                parent_id: Some(root_id),
                sender_title: self.normalized_user_title_untracked(),
                sender_avatar_url: self.current_user_avatar_url.get_untracked(),
                pending_outbox: is_live,
                attachments,
                ..ChatMessageItem::new_base(optimistic_id, ch_id, self.current_user_id.get_untracked(), self.current_user_name.get_untracked(), body.clone(), now, self.format_date_group(now))
            };
            let prev_thread_meta = self.threads_meta.with_untracked(|m| m.get(&root_id).cloned());
            let thread_scrolled_up = self.thread_show_scroll_to_bottom.get_untracked()
                || self.thread_unread_below_count.get_untracked() > 0
                || self.thread_scroll_to_message_request.get_untracked().is_some();
            self.release_upload_item_previews(ComposerScope::Thread, true);
            batch(|| {
                self.messages.update(|all| {
                    if let Some(root) = all.iter_mut().find(|m| m.id == root_id) { root.reply_count += 1; }
                    if !reply.pending_outbox {
                        reply.seq = next_local_channel_seq(all, ch_id);
                    }
                    insert_message_sorted(all, reply);
                });
                update_vec_item(self.threads_list, |m| m.id == root_id, |root| {
                    root.reply_count = root.reply_count.saturating_add(1);
                });
                let ch_name = self.channels.with_untracked(|chs| {
                    chs.iter().find(|c| c.id == ch_id).map(|c| c.name.clone()).unwrap_or_default()
                });
                let me_uid = self.current_user_id.get_untracked();
                let me_name = self.current_user_name.get_untracked();
                let was_following = self.is_thread_followed_untracked(root_id);
                self.threads_meta.update(|meta| {
                    let entry = meta.entry(root_id).or_insert_with(|| ThreadSummaryMeta {
                        channel_name: ch_name.clone(),
                        last_reply_text: String::new(),
                        last_reply_sender_name: String::new(),
                        last_reply_sender_id: None,
                        last_reply_attachment_kind: None,
                        last_reply_seq: 0,
                        last_reply_id: None,
                        last_reply_at: now,
                        following: was_following,
                        participant_ids: Vec::new(),
                        participant_names: Vec::new(),
                    });
                    entry.last_reply_text = body.clone();
                    entry.last_reply_sender_name = me_name.clone();
                    entry.last_reply_sender_id = me_uid;
                    entry.last_reply_attachment_kind = att_kind;
                    entry.last_reply_id = Some(optimistic_id);
                    entry.last_reply_at = now;
                    if let Some(uid) = me_uid && !entry.participant_ids.contains(&uid) {
                        entry.participant_ids.push(uid);
                        entry.participant_names.push(me_name);
                    }
                });
                if !att_reqs.is_empty() && !self.instant_reused_file_ids.with_untracked(HashSet::is_empty) {
                    self.instant_reused_file_ids.update(|s| {
                        for req in &att_reqs {
                            s.remove(&req.file_id);
                        }
                    });
                }
                set_defaults!(
                    self.thread_reply_draft, self.thread_pending_attachments,
                    self.thread_upload_items, self.thread_emoji_open, self.emoji_picker_for_thread,
                    self.thread_mention_manual_open, self.mention_picker_query,
                    self.mention_picker_online_only, self.mention_picker_multi_select,
                    self.mention_picker_selected_ids,
                    self.thread_show_scroll_to_bottom, self.thread_unread_below_count,
                    self.thread_scroll_to_message_request,
                );
                self.thread_send_seq
                    .set(self.thread_send_seq.get_untracked().wrapping_add(1));
                self.thread_scroll_to_bottom_animate.set(thread_scrolled_up);
                self.thread_scroll_to_bottom_seq
                    .set(self.thread_scroll_to_bottom_seq.get_untracked().wrapping_add(1));
            });
            if is_live {
                crate::local_cache::enqueue_outbox_entry(
                    self.current_user_id.get_untracked(),
                    optimistic_id,
                    ch_id,
                    Some(root_id),
                    body.clone(),
                    att_reqs.clone(),
                    mention_ids.clone(),
                    None,
                );
                live_api::send_live_reply(self, root_id, ch_id, optimistic_id, body, att_reqs, mention_ids, prev_thread_meta);
            }
            self.trigger_haptic(nsh_core::Haptic::Impact(nsh_core::HapticImpact::Light));
            true
        }
        pub fn toggle_reaction(self, msg_id: Uuid, emoji: &str) {
            if self.is_live_restoring_untracked() {
                self.toast_restoring_or_offline();
                return;
            }
            self.trigger_haptic(nsh_core::Haptic::Selection);
            let mut added = false;
            self.messages.update(|all| {
                if let Some(msg) = all.iter_mut().find(|m| m.id == msg_id) {
                    if let Some(rx) = msg.reactions.iter_mut().find(|r| r.emoji == emoji) {
                        rx.mine = !rx.mine;
                        added = rx.mine;
                        rx.count = if rx.mine { rx.count + 1 } else { rx.count.saturating_sub(1) };
                    } else {
                        added = true;
                        msg.reactions.push(ReactionItem { emoji: emoji.to_string(), count: 1, mine: true });
                    }
                    msg.reactions.retain(|r| r.count > 0);
                }
            });
            if added {
                self.record_recent_emoji(emoji);
            }
            if self.is_live_connected_untracked() { live_api::toggle_live_reaction(self, msg_id, emoji.to_string()); }
        }
        pub fn toggle_pin(self, msg_id: Uuid) {
            self.set_pin_state(msg_id, None);
        }
        /// Idempotent unpin used by the Pinned Messages pane `×` button and
        /// action sheets so double-taps can never accidentally re-pin a message.
        pub fn unpin_message(self, msg_id: Uuid) {
            self.set_pin_state(msg_id, Some(false));
        }
        /// Idempotently applies `next_pinned` for `msg_id` across all in-memory views
        /// and adjusts `channel.pinned_count` at most once (only when the observed state
        /// actually flips). Never inserts another channel's item into the currently active
        /// channel's `pinned_items` list.
        pub(crate) fn apply_message_pin_state_local(
            self,
            msg_id: Uuid,
            ch_id: Uuid,
            next_pinned: bool,
            pin_item: Option<ChatMessageItem>,
            pin_meta: Option<PinnedMeta>,
        ) {
            let prev_pinned_known = [
                self.messages,
                self.saved_items,
                self.later_items,
                self.mentions_list,
                self.threads_list,
                self.search_results,
            ]
            .into_iter()
            .find_map(|sig| {
                sig.with_untracked(|list| list.iter().find(|m| m.id == msg_id).map(|m| m.pinned))
            })
            .or_else(|| {
                self.pinned_items
                    .with_untracked(|items| items.iter().any(|m| m.id == msg_id).then_some(true))
            });
            let active_matches = !ch_id.is_nil() && self.active_channel_id.get_untracked() == ch_id;
            batch(|| {
                for sig in [
                    self.messages,
                    self.saved_items,
                    self.later_items,
                    self.mentions_list,
                    self.threads_list,
                    self.search_results,
                ] {
                    update_vec_item(sig, |m| m.id == msg_id, |m| {
                        m.pinned = next_pinned;
                    });
                }
                if next_pinned {
                    if active_matches {
                        if let Some(mut item) = pin_item {
                            item.pinned = true;
                            self.pinned_items.update(|pinned| {
                                pinned.retain(|m| m.id != msg_id);
                                pinned.insert(0, item);
                            });
                        }
                        if let Some(meta) = pin_meta {
                            self.pinned_meta.update(|m| {
                                m.insert(msg_id, meta);
                            });
                        }
                    }
                } else {
                    self.pinned_items.update(|pinned| {
                        pinned.retain(|m| m.id != msg_id);
                    });
                    if self.pinned_meta.with_untracked(|m| m.contains_key(&msg_id)) {
                        self.pinned_meta.update(|meta| {
                            meta.remove(&msg_id);
                        });
                    }
                    if matches!(self.overlay.get_untracked(), Some(ActiveOverlay::PinnedActionSheet(id)) if id == msg_id)
                    {
                        self.overlay.set(None);
                    }
                }
                if !ch_id.is_nil() && prev_pinned_known.is_some_and(|prev| prev != next_pinned) {
                    update_vec_item(self.channels, |c| c.id == ch_id, |c| {
                        c.pinned_count = if next_pinned {
                            c.pinned_count.saturating_add(1)
                        } else {
                            c.pinned_count.saturating_sub(1)
                        };
                    });
                }
            });
        }
        fn set_pin_state(self, msg_id: Uuid, desired: Option<bool>) {
            if self.is_live_restoring_untracked() {
                self.toast_restoring_or_offline();
                return;
            }
            let found_msg = [
                self.messages,
                self.pinned_items,
                self.saved_items,
                self.later_items,
                self.mentions_list,
                self.threads_list,
                self.search_results,
            ]
            .into_iter()
            .find_map(|sig| sig.with_untracked(|list| list.iter().find(|m| m.id == msg_id).cloned()));
            let Some(mut target_msg) = found_msg else {
                return;
            };
            let was_pinned = self
                .messages
                .with_untracked(|all| all.iter().find(|m| m.id == msg_id).map(|m| m.pinned))
                .unwrap_or_else(|| {
                    target_msg.pinned
                        || self
                            .pinned_items
                            .with_untracked(|pinned| pinned.iter().any(|m| m.id == msg_id))
                });
            let next_pinned = desired.unwrap_or(!was_pinned);
            if next_pinned == was_pinned {
                return;
            }
            let ch_id = target_msg.channel_id;
            let prev_item = self
                .pinned_items
                .with_untracked(|pinned| pinned.iter().find(|m| m.id == msg_id).cloned())
                .or_else(|| was_pinned.then(|| target_msg.clone()));
            let prev_meta = self.pinned_meta.with_untracked(|m| m.get(&msg_id).cloned());
            target_msg.pinned = next_pinned;
            let ch_name = self
                .channels
                .with_untracked(|chs| chs.iter().find(|c| c.id == ch_id).map(|c| c.name.clone()))
                .unwrap_or_default();
            // Invalidate any stale in-flight `fetch_channel_pinned` response so it cannot overwrite this op.
            self.pinned_fetch_seq
                .set(self.pinned_fetch_seq.get_untracked().wrapping_add(1));
            let op_gen = self.pin_mut_seq.with(|g| {
                *g = g.wrapping_add(1);
                *g
            });
            let next_meta = next_pinned.then(|| PinnedMeta {
                channel_name: ch_name,
                pinned_at: Utc::now(),
            });
            batch(|| {
                self.apply_message_pin_state_local(
                    msg_id,
                    ch_id,
                    next_pinned,
                    next_pinned.then_some(target_msg),
                    next_meta,
                );
                set_defaults!(self.context_menu_message_id, self.image_context_menu_key, self.link_context_menu_key, self.hover_menu_open);
            });
            self.toast_info(if next_pinned { "toastMessagePinned" } else { "toastMessageUnpinned" });
            if self.is_live_connected_untracked() {
                live_api::toggle_live_pin(
                    self,
                    msg_id,
                    ch_id,
                    next_pinned,
                    was_pinned,
                    prev_item,
                    prev_meta,
                    op_gen,
                );
            }
        }
        fn toggle_bookmark_list(self, msg_id: Uuid, ids_sig: Signal<HashSet<Uuid>>, items_sig: Signal<Vec<ChatMessageItem>>, sync_saved: bool, on_key: &str, off_key: &str) -> bool {
            let mut active = false;
            batch(|| {
                ids_sig.update(|ids| { active = !ids.remove(&msg_id); if active { ids.insert(msg_id); } });
                let mut snap = None;
                if sync_saved { update_vec_item(self.messages, |m| m.id == msg_id, |m| { m.saved = active; snap = Some(m.clone()); }); }
                if active && snap.is_none() {
                    snap = [self.messages, self.mentions_list, self.threads_list, self.saved_items, self.later_items, self.pinned_items, self.search_results]
                        .into_iter()
                        .find_map(|sig| sig.with_untracked(|all| all.iter().find(|m| m.id == msg_id).cloned()));
                }
                if sync_saved {
                    if active {
                        let ch_name = snap.as_ref().and_then(|m| {
                            self.channels.with_untracked(|chs| chs.iter().find(|c| c.id == m.channel_id).map(|c| c.name.clone()))
                        }).unwrap_or_default();
                        self.saved_meta.update(|meta| {
                            meta.insert(msg_id, SavedMeta { channel_name: ch_name, saved_at: Utc::now() });
                        });
                    } else {
                        self.saved_meta.update(|meta| { meta.remove(&msg_id); });
                    }
                } else if active {
                    let ch_name = snap.as_ref().and_then(|m| {
                        self.channels.with_untracked(|chs| chs.iter().find(|c| c.id == m.channel_id).map(|c| c.name.clone()))
                    }).unwrap_or_default();
                    self.later_meta.update(|meta| {
                        meta.insert(msg_id, LaterMeta { channel_name: ch_name, saved_at: Utc::now() });
                    });
                } else {
                    self.later_meta.update(|meta| { meta.remove(&msg_id); });
                }
                items_sig.update(|items| {
                    if active { if let Some(m) = snap && !items.iter().any(|x| x.id == msg_id) { items.insert(0, m); } }
                    else { items.retain(|x| x.id != msg_id); }
                });
                set_defaults!(self.context_menu_message_id, self.image_context_menu_key, self.link_context_menu_key, self.hover_menu_open);
            });
            self.toast_info(if active { on_key } else { off_key });
            active
        }
        fn close_workspace_scoped_overlay(self) {
            if self.overlay.with_untracked(|ov| ov.as_ref().is_some_and(|ov| !matches!(
                ov,
                ActiveOverlay::JoinWorkspace | ActiveOverlay::VerifyEmail | ActiveOverlay::ForgotPassword
                | ActiveOverlay::ChangePassword | ActiveOverlay::ManageSessions
                | ActiveOverlay::ConfirmRevokeSession { .. } | ActiveOverlay::ConfirmRevokeOtherSessions
                | ActiveOverlay::EditProfileName | ActiveOverlay::EditProfileTitle | ActiveOverlay::AvatarCrop
                | ActiveOverlay::AvatarActionSheet | ActiveOverlay::ConfirmRemoveAvatar
                | ActiveOverlay::QuietHourPicker { .. }
                | ActiveOverlay::CustomStatusSheet | ActiveOverlay::MobileFocusSheet | ActiveOverlay::ConfirmSignOut | ActiveOverlay::ConfirmClearCache | ActiveOverlay::CreateWorkspace
            ))) {
                self.close_overlay();
                if self.file_preview_content.with_untracked(Option::is_some) { self.file_preview_content.set(None); }
                if self.file_preview_parsed.with_untracked(Option::is_some) { self.file_preview_parsed.set(None); }
                if self.file_preview_error.with_untracked(Option::is_some) { self.file_preview_error.set(None); }
                if self.file_preview_loading_id.with_untracked(Option::is_some) { self.file_preview_loading_id.set(None); }
            }
        }
        fn close_channel_scoped_overlay(
            self,
            target_channel_id: Option<Uuid>,
            removed_message_ids: &HashSet<Uuid>,
            removed_file_ids: &HashSet<Uuid>,
            active_channel_closing: bool,
        ) {
            let should_close = self.overlay.with_untracked(|ov| match ov {
                None => false,
                Some(
                    ActiveOverlay::ChannelContextMenu(cid)
                    | ActiveOverlay::ChannelSettings(cid)
                    | ActiveOverlay::ChannelNotifyLevelSheet { channel_id: cid, .. }
                    | ActiveOverlay::ExportChannel { channel_id: cid, .. }
                    | ActiveOverlay::ConfirmLeaveChannel { channel_id: cid, .. }
                    | ActiveOverlay::ConfirmLeaveGroupDm { channel_id: cid, .. }
                    | ActiveOverlay::ConfirmClearDmHistory { channel_id: cid, .. }
                    | ActiveOverlay::ConfirmDeleteChannel { channel_id: cid, .. }
                    | ActiveOverlay::ConfirmClearComposerAttachments { channel_id: cid, .. }
                    | ActiveOverlay::ScheduleComposer { channel_id: cid, .. }
                    | ActiveOverlay::ConfirmRotateEmailInbox { channel_id: cid },
                ) => target_channel_id.map_or(active_channel_closing, |tid| *cid == tid),
                Some(ActiveOverlay::UploadQuotaBlocked(_)) => active_channel_closing,
                Some(
                    ActiveOverlay::ConfirmDeleteMessage(mid)
                    | ActiveOverlay::MessageActionSheet(mid)
                    | ActiveOverlay::MentionActionSheet(mid)
                    | ActiveOverlay::LaterActionSheet(mid)
                    | ActiveOverlay::SavedActionSheet(mid)
                    | ActiveOverlay::PinnedActionSheet(mid)
                    | ActiveOverlay::ThreadActionSheet(mid),
                ) => active_channel_closing || removed_message_ids.contains(mid),
                Some(
                    ActiveOverlay::FilePreview { file_id, .. }
                    | ActiveOverlay::VideoPlayer { file_id, .. },
                ) => active_channel_closing || file_id.is_some_and(|fid| removed_file_ids.contains(&fid)),
                Some(
                    ActiveOverlay::ForwardAttachment { file_id, .. }
                    | ActiveOverlay::WebShareReady { file_id, .. },
                ) => active_channel_closing || removed_file_ids.contains(file_id),
                Some(ActiveOverlay::ImageLightbox { file_id, gallery, .. }) => {
                    active_channel_closing
                        || file_id.is_some_and(|fid| removed_file_ids.contains(&fid))
                        || gallery.iter().any(|a| removed_file_ids.contains(&a.id))
                }
                Some(
                    ActiveOverlay::FileActionSheet(fid)
                    | ActiveOverlay::ConfirmDeleteFile { file_id: fid, .. },
                ) => removed_file_ids.contains(fid),
                Some(
                    ActiveOverlay::ChannelWebhooks
                    | ActiveOverlay::ConfirmRevokeWebhook { .. }
                    | ActiveOverlay::InsertLink
                    | ActiveOverlay::EmojiPicker
                    | ActiveOverlay::MentionPicker
                    | ActiveOverlay::MobileComposerPlusTray
                    | ActiveOverlay::MobileThreadPlusTray
                    | ActiveOverlay::MobileCameraModeSheet(_)
                    | ActiveOverlay::ScheduledMessages
                    | ActiveOverlay::ConfirmDeleteScheduled { .. }
                    | ActiveOverlay::FreeCopyDialog { .. }
                    | ActiveOverlay::ExpandedTable(_)
                    | ActiveOverlay::LinkActionSheet { .. },
                ) => active_channel_closing,
                Some(
                    ActiveOverlay::CreateWorkspace
                    | ActiveOverlay::JoinWorkspace
                    | ActiveOverlay::VerifyEmail
                    | ActiveOverlay::ForgotPassword
                    | ActiveOverlay::ChangePassword
                    | ActiveOverlay::ManageSessions
                    | ActiveOverlay::ConfirmRevokeSession { .. }
                    | ActiveOverlay::ConfirmRevokeOtherSessions
                    | ActiveOverlay::EditProfileName
                    | ActiveOverlay::EditProfileTitle
                    | ActiveOverlay::AvatarCrop
                    | ActiveOverlay::AvatarActionSheet
                    | ActiveOverlay::ConfirmRemoveAvatar
                    | ActiveOverlay::QuietHourPicker { .. }
                    | ActiveOverlay::CustomStatusSheet
                    | ActiveOverlay::MobileFocusSheet
                    | ActiveOverlay::ConfirmSignOut
                    | ActiveOverlay::ConfirmClearCache
                    | ActiveOverlay::CreateChannel
                    | ActiveOverlay::InviteWorkspace
                    | ActiveOverlay::InviteQrCode { .. }
                    | ActiveOverlay::ConfirmResetInvite { .. }
                    | ActiveOverlay::ConfirmRevokeInvite { .. }
                    | ActiveOverlay::ConfirmForfeitFoundingLock { .. }
                    | ActiveOverlay::ConfirmMarkAllThreadsRead
                    | ActiveOverlay::ConfirmMarkAllMentionsRead
                    | ActiveOverlay::ConfirmMarkAllDmsRead
                    | ActiveOverlay::WorkspaceRename
                    | ActiveOverlay::StartDirectMessage
                    | ActiveOverlay::ChannelDirectory
                    | ActiveOverlay::CreateCategory
                    | ActiveOverlay::RenameCategory { .. }
                    | ActiveOverlay::ConfirmDeleteCategory { .. }
                    | ActiveOverlay::ConfirmRemoveMember { .. }
                    | ActiveOverlay::ConfirmDeactivateMember { .. }
                    | ActiveOverlay::ConfirmPromoteAdmin { .. }
                    | ActiveOverlay::MemberActionSheet(_)
                    | ActiveOverlay::MemberProfile(_)
                    | ActiveOverlay::AuditFilterSheet
                    | ActiveOverlay::FilesChannelPickerSheet
                    | ActiveOverlay::FilesSortPickerSheet
                    | ActiveOverlay::CreateWorkspaceExport { .. }
                    | ActiveOverlay::RequestPersonalExport
                    | ActiveOverlay::CreateSiemToken
                    | ActiveOverlay::SiemTokenCreated { .. }
                    | ActiveOverlay::ConfirmCancelExport { .. }
                    | ActiveOverlay::ConfirmRevokeSiemToken { .. }
                    | ActiveOverlay::InviteGuest
                    | ActiveOverlay::ConfirmRevokeGuest { .. }
                    | ActiveOverlay::ConfirmRevokeScimToken { .. }
                    | ActiveOverlay::WorkspaceSsoConfig
                    | ActiveOverlay::WorkspaceScimTokens
                    | ActiveOverlay::WorkspaceWhiteLabel
                    | ActiveOverlay::ConnectIntegration { .. }
                    | ActiveOverlay::ImportWizard { .. }
                    | ActiveOverlay::ConfirmCancelImport { .. }
                    | ActiveOverlay::ConfirmRollbackImport { .. }
                    | ActiveOverlay::MobileQuickActions
                    | ActiveOverlay::DesktopUpdateDialog
                    | ActiveOverlay::NotebookSecurity
                    | ActiveOverlay::NotebookForgotPassword
                    | ActiveOverlay::NotebookShare(_)
                    | ActiveOverlay::NotebookNewTemplate
                    | ActiveOverlay::NotebookMoreSheet(_)
                    | ActiveOverlay::NotebookFolderEditor { .. }
                    | ActiveOverlay::ConfirmDeleteNotebookFolder(_)
                    | ActiveOverlay::NotebookMoveToFolder(_)
                    | ActiveOverlay::NotebookFolderActionsSheet(_)
                    | ActiveOverlay::NotebookImageLightbox { .. }
                    | ActiveOverlay::ConfirmTrashNotebookNote(_)
                    | ActiveOverlay::ConfirmDestroyNotebookNote(_)
                    | ActiveOverlay::ConfirmDeleteNotebookBlock { .. }
                    | ActiveOverlay::ConfirmDeleteNotebookImage { .. }
                    | ActiveOverlay::ConfirmResetNotebookVault
                    | ActiveOverlay::CameraPermissionDenied { .. }
                    | ActiveOverlay::CreateBot
                    | ActiveOverlay::EditBot { .. }
                    | ActiveOverlay::BotTokenOnce { .. }
                    | ActiveOverlay::ConfirmRotateBotToken { .. }
                    | ActiveOverlay::ConfirmRevokeBot { .. }
                    | ActiveOverlay::CreateSlashCommand
                    | ActiveOverlay::EditSlashCommand { .. }
                    | ActiveOverlay::SlashSecretOnce { .. }
                    | ActiveOverlay::ConfirmRotateSlashSecret { .. }
                    | ActiveOverlay::ConfirmDeleteSlashCommand { .. },
                ) => false,
                Some(ActiveOverlay::MediaStaging) => {
                    active_channel_closing
                        || self.media_staging.with_untracked(|opt| {
                            opt.as_ref().is_some_and(|st| {
                                target_channel_id.is_some_and(|tid| st.channel_id == tid)
                            })
                        })
                }
            });
            if should_close {
                if self.media_staging.with_untracked(Option::is_some) {
                    crate::media_staging::dismiss_media_staging_and_cleanup(self);
                }
                self.overlay.set(None);
                let _ = self.begin_file_preview_request();
                if self.web_share_ready_bytes.with_untracked(Option::is_some) {
                    self.web_share_ready_bytes.set(None);
                }
                if self.lightbox_mobile_sheet_open.get_untracked() {
                    self.lightbox_mobile_sheet_open.set(false);
                }
                if self.video_mobile_sheet_open.get_untracked() {
                    self.video_mobile_sheet_open.set(false);
                }
            }
        }
        pub(crate) fn clear_active_channel_ephemeral_state(self, target_channel_id: Option<Uuid>) {
            self.discard_composer_attachments_and_uploads(ComposerScope::Thread);
            batch(|| {
                self.notebook.panel_editing.set(false);
                self.right_panel.set(RightPanel::None);
                self.pad_sidebar_drawer_open.set(false);
                set_defaults!(
                    self.active_thread_root_id, self.thread_reply_draft,
                    self.thread_editing_message_id, self.thread_editing_original_body, self.stashed_thread_pre_edit_draft,
                    self.thread_formatting_bar_open, self.thread_emoji_open,
                    self.emoji_picker_for_thread, self.emoji_target_message_id, self.reaction_picker_anchor,
                    self.channel_notify_menu_open,
                    self.hovered_message_id, self.hover_menu_open, self.context_menu_message_id, self.image_context_menu_key, self.link_context_menu_key,
                    self.typing_indicator, self.first_unread_message_id, self.pending_unread_read_seq, self.unread_below_count,
                    self.show_scroll_to_bottom, self.scroll_to_bottom_animate,
                    self.thread_show_scroll_to_bottom, self.thread_unread_below_count,
                    self.thread_scroll_to_message_request, self.thread_scroll_to_bottom_animate,
                    self.composer_preview_mode, self.composer_emoji_open, self.composer_plus_menu_open, self.composer_drag_hover,
                    self.mention_picker_query, self.mention_picker_online_only, self.mention_picker_for_thread,
                    self.mention_picker_multi_select, self.mention_picker_selected_ids,
                    self.composer_mention_manual_open, self.thread_mention_manual_open,
                    self.file_preview_content, self.file_preview_parsed, self.file_preview_error, self.file_preview_loading_id, self.channel_webhooks,
                );
                self.reset_composer_ephemeral();
                self.close_channel_scoped_overlay(target_channel_id, &HashSet::new(), &HashSet::new(), true);
            });
        }
        pub(crate) fn record_known_workspace_channel(self, workspace_id: Uuid, channel_id: Uuid) {
            if workspace_id.is_nil() || channel_id.is_nil() { return; }
            self.known_workspace_channels.with(|m| {
                m.entry(workspace_id).or_default().insert(channel_id);
            });
        }
        pub(crate) fn mark_channel_rejoined(self, channel_id: Uuid, seq: u64) {
            if channel_id.is_nil() { return; }
            self.channel_rejoin_seq.with(|m| {
                let e = m.entry(channel_id).or_insert(0);
                *e = (*e).max(seq);
            });
            clear_channel_purged_from_sidebar_snapshots(channel_id);
            crate::local_cache::record_channel_rejoin_at(channel_id, seq);
        }
        pub(crate) fn mark_workspace_channels_sync(self, workspace_id: Uuid, seq: u64) {
            if workspace_id.is_nil() { return; }
            self.workspace_channels_sync_seq.with(|m| {
                let e = m.entry(workspace_id).or_insert(0);
                *e = (*e).max(seq);
            });
        }
        pub(crate) fn mark_workspace_wildcard_grant(self, workspace_id: Uuid, seq: u64) {
            if workspace_id.is_nil() { return; }
            self.workspace_wildcard_grant_seq.with(|m| {
                let e = m.entry(workspace_id).or_insert(0);
                *e = (*e).max(seq);
            });
        }
        pub(crate) fn mark_workspaces_list_sync(self, seq: u64) {
            self.workspaces_list_sync_seq.with(|v| *v = (*v).max(seq));
        }
        pub(crate) fn mark_latest_invite_req(self, req_seq: u64) {
            self.latest_invite_req_seq.with(|latest| *latest = (*latest).max(req_seq));
            self.pending_invite_switch.with(|slot| {
                if slot.is_some_and(|(_, confirm_after_seq)| confirm_after_seq < req_seq) {
                    *slot = None;
                }
            });
        }
        pub(crate) fn claim_latest_invite_nav_intent(self, req_seq: u64) -> bool {
            self.latest_invite_req_seq.with(|latest| {
                if req_seq >= *latest {
                    *latest = req_seq;
                    true
                } else {
                    false
                }
            })
        }
        pub(crate) fn mark_latest_channel_nav_req(self, req_seq: u64) {
            self.latest_channel_nav_seq.with(|latest| *latest = (*latest).max(req_seq));
        }
        pub(crate) fn claim_latest_channel_nav_intent(self, req_seq: u64) -> bool {
            self.latest_channel_nav_seq.with(|latest| {
                if req_seq >= *latest {
                    *latest = req_seq;
                    true
                } else {
                    false
                }
            })
        }
        pub(crate) fn sync_rename_workspace_input_if_idle(self, name: String) {
            if !self.overlay.with_untracked(|ov| matches!(ov, Some(ActiveOverlay::WorkspaceRename))) {
                self.rename_workspace_input.set(name);
            }
        }
        pub(crate) fn is_workspace_revoked_since(self, workspace_id: Uuid, req_seq: u64) -> bool {
            self.workspace_revoke_seq
                .with(|m| m.get(&workspace_id).copied().unwrap_or(0) > req_seq)
        }
        pub(crate) fn is_channel_currently_purged(self, channel_id: Uuid) -> bool {
            let purge_seq = self
                .channel_purge_seq
                .with(|m| m.get(&channel_id).copied().unwrap_or(0));
            if purge_seq == 0 {
                return false;
            }
            let rejoin_seq = self
                .channel_rejoin_seq
                .with(|m| m.get(&channel_id).copied().unwrap_or(0));
            purge_seq > rejoin_seq
        }
        pub(crate) fn filter_unpurged_categories_at(
            self,
            mut cats: Vec<ChannelCategoryDto>,
            req_seq: u64,
            allowed_channel_ids: Option<&HashSet<Uuid>>,
        ) -> Vec<ChannelCategoryDto> {
            self.channel_purge_seq.with(|purges| {
                for cat in &mut cats {
                    cat.channel_ids.retain(|cid| {
                        purges.get(cid).copied().unwrap_or(0) <= req_seq
                            && allowed_channel_ids.is_none_or(|allowed| allowed.contains(cid))
                    });
                }
            });
            cats
        }
        pub(crate) fn mark_workspace_revoked(self, workspace_id: Uuid, seq: u64) {
            if workspace_id.is_nil() { return; }
            self.workspace_revoke_seq.with(|m| {
                let e = m.entry(workspace_id).or_insert(0);
                *e = (*e).max(seq);
            });
            self.pending_invite_switch.with(|slot| {
                if slot.is_some_and(|(wid, rseq)| wid == workspace_id && seq > rseq) {
                    *slot = None;
                }
            });
            self.known_workspace_channels.with(|m| { m.remove(&workspace_id); });
            self.last_active_channels.with(|m| { m.remove(&workspace_id); });
            self.mark_workspace_channels_sync(workspace_id, seq);
            purge_workspace_from_persistent_snapshots(workspace_id);
            crate::local_cache::clear_workspace_cached_categories_at(workspace_id, seq);
        }
        pub(crate) fn purge_channel_data(self, channel_id: Uuid) {
            batch(|| {
                let mut removed_ids = HashSet::new();
                let mut removed_meta_keys = HashSet::new();
                let mut removed_file_ids = HashSet::new();
                for sig in [self.messages, self.pinned_items, self.saved_items, self.later_items, self.mentions_list, self.threads_list, self.search_results] {
                    if sig.with_untracked(|list| {
                        let mut found = false;
                        for m in list.iter().filter(|m| m.channel_id == channel_id) {
                            removed_ids.insert(m.id);
                            removed_meta_keys.insert(m.id);
                            removed_meta_keys.insert(m.stable_key());
                            if let Some(ck) = m.client_key {
                                removed_meta_keys.insert(ck);
                            }
                            for a in &m.attachments {
                                removed_file_ids.insert(a.id);
                            }
                            found = true;
                        }
                        found
                    }) { sig.update(|list| list.retain(|m| m.channel_id != channel_id)); }
                }
                self.workspace_files.with_untracked(|files| {
                    for f in files.iter().filter(|f| f.channel_id == Some(channel_id)) {
                        removed_file_ids.insert(f.id);
                    }
                });
                // Do NOT bump the global cache generation here: media/thumbhash/unfurl
                // workers treat a generation change as "everything was reset" and bail
                // without releasing their inflight keys or active-worker slots, which
                // would strand loads for every *other* channel. In-flight fetches for
                // the purged files are cancelled per file instead: removing their keys
                // from `file_url_inflight` / `thumbhash_inflight` below makes the
                // workers discard late results (L5).
                if !removed_file_ids.is_empty() {
                    crate::live_api_ext::evict_cached_media_for_file_ids(
                        removed_file_ids.iter().copied().collect(),
                    );
                    // Evict channel-scoped media caches, blob URLs, thumbhashes, inflight queues,
                    // and active text previews immediately on channel purge (L5).
                    self.resolved_file_urls.retain_with(
                        |(fid, _), _| !removed_file_ids.contains(fid),
                        |u| revoke_blob_url_if_needed(u.as_str()),
                    );
                    self.direct_url_expiries
                        .with(|m| m.retain(|(fid, _), _| !removed_file_ids.contains(fid)));
                    self.thumbhash_srcs
                        .retain_with(|fid, _| !removed_file_ids.contains(fid), |_| {});
                    self.resolved_media_dimensions
                        .retain_with(|fid, _| !removed_file_ids.contains(fid), |_| {});
                    self.video_poster_settled
                        .retain_with(|fid, _| !removed_file_ids.contains(fid), |_| {});
                    self.file_url_inflight
                        .with(|s| s.retain(|(fid, _)| !removed_file_ids.contains(fid)));
                    self.media_queue
                        .with(|q| q.retain(|j| !removed_file_ids.contains(&j.file_id)));
                    self.thumbhash_inflight
                        .with(|s| s.retain(|fid| !removed_file_ids.contains(fid)));
                    self.thumbhash_queue
                        .with(|q| q.retain(|(fid, ..)| !removed_file_ids.contains(fid)));
                    if self
                        .file_preview_content
                        .with_untracked(|p| p.as_ref().is_some_and(|(fid, _)| removed_file_ids.contains(fid)))
                    {
                        self.file_preview_content.set(None);
                    }
                    if self
                        .file_preview_parsed
                        .with_untracked(|p| p.as_ref().is_some_and(|(fid, _)| removed_file_ids.contains(fid)))
                    {
                        self.file_preview_parsed.set(None);
                    }
                    if self
                        .file_preview_error
                        .with_untracked(|p| p.as_ref().is_some_and(|(fid, _)| removed_file_ids.contains(fid)))
                    {
                        self.file_preview_error.set(None);
                    }
                    if self
                        .file_preview_loading_id
                        .with_untracked(|p| p.is_some_and(|fid| removed_file_ids.contains(&fid)))
                    {
                        self.file_preview_loading_id.set(None);
                    }
                }
                if !removed_ids.is_empty() {
                    for sig in [self.saved_ids, self.later_ids] {
                        if sig.with_untracked(|s| removed_ids.iter().any(|id| s.contains(id))) { sig.update(|s| s.retain(|id| !removed_ids.contains(id))); }
                    }
                    if self.mentions_meta.with_untracked(|m| removed_ids.iter().any(|id| m.contains_key(id))) {
                        self.mentions_meta.update(|m| { for id in &removed_ids { m.remove(id); } });
                    }
                    if self.later_meta.with_untracked(|m| removed_ids.iter().any(|id| m.contains_key(id))) {
                        self.later_meta.update(|m| { for id in &removed_ids { m.remove(id); } });
                    }
                    if self.saved_meta.with_untracked(|m| removed_ids.iter().any(|id| m.contains_key(id))) {
                        self.saved_meta.update(|m| { for id in &removed_ids { m.remove(id); } });
                    }
                    if self.pinned_meta.with_untracked(|m| removed_ids.iter().any(|id| m.contains_key(id))) {
                        self.pinned_meta.update(|m| { for id in &removed_ids { m.remove(id); } });
                    }
                    if self.threads_meta.with_untracked(|m| removed_ids.iter().any(|id| m.contains_key(id))) {
                        self.threads_meta.update(|m| { for id in &removed_ids { m.remove(id); } });
                    }
                    if self.followed_thread_ids.with_untracked(|s| removed_ids.iter().any(|id| s.contains(id))) {
                        self.followed_thread_ids.update(|s| s.retain(|id| !removed_ids.contains(id)));
                    }
                    if self.thread_unread_counts.with_untracked(|m| removed_ids.iter().any(|id| m.contains_key(id))) {
                        self.thread_unread_counts.update(|m| { for id in &removed_ids { m.remove(id); } });
                    }
                    self.thread_read_sync.with(|m| {
                        for id in &removed_ids {
                            m.remove(id);
                        }
                    });
                    self.prune_message_metadata_maps(&removed_meta_keys);
                }
                if self.channel_categories.with_untracked(|cats| cats.iter().any(|c| c.channel_ids.contains(&channel_id))) {
                    self.channel_categories.update(|cats| { for cat in cats { cat.channel_ids.retain(|id| *id != channel_id); } });
                }
                retain_vec_if(self.channel_webhooks, |w| w.channel_id != channel_id);
                if self.channel_drafts.with_untracked(|m| m.contains_key(&channel_id)) {
                    self.channel_drafts.update(|m| { m.remove(&channel_id); });
                }
                self.discard_stashed_channel_attachments(channel_id);
                self.discard_stashed_thread_attachments_for_channel_or_roots(
                    Some(channel_id),
                    &removed_ids,
                );
                // Even when `channel_id` is not `active_channel_id` (e.g. replying in RailView::Threads
                // or a side thread drawer for another channel), discard active thread uploads & close
                // the thread panel if the active thread root belonged to this purged channel.
                if self
                    .active_thread_root_id
                    .get_untracked()
                    .is_some_and(|rid| removed_ids.contains(&rid))
                {
                    self.discard_composer_attachments_and_uploads(ComposerScope::Thread);
                    self.active_thread_root_id.set(None);
                    if self.right_panel.get_untracked() == RightPanel::Thread {
                        self.right_panel.set(RightPanel::None);
                        self.pad_sidebar_drawer_open.set(false);
                    }
                }
                retain_vec_if(self.workspace_files, |f| f.channel_id != Some(channel_id));
                if self.files_channel_filter.get_untracked() == Some(channel_id) {
                    self.files_channel_filter.set(None);
                }
                if self.reply_targets.with_untracked(|m| m.contains_key(&channel_id)) {
                    self.reply_targets.update(|m| {
                        m.remove(&channel_id);
                    });
                }
                self.channel_read_sync.with(|m| {
                    m.remove(&channel_id);
                });
                self.channel_notify_levels.with(|m| {
                    m.remove(&channel_id);
                });
                if self
                    .external_channel_unread_counts
                    .with_untracked(|ext| ext.contains_key(&channel_id))
                {
                    self.external_channel_unread_counts.update(|ext| {
                        ext.remove(&channel_id);
                    });
                }
                self.recent_channel_lru.with(|lru| lru.retain(|&id| id != channel_id));
                self.known_nonempty_draft_channels.with(|s| s.remove(&channel_id));
                self.known_workspace_channels.with(|m| {
                    for set in m.values_mut() { set.remove(&channel_id); }
                });
                self.last_active_channels.with(|m| {
                    m.retain(|_, cid| *cid != channel_id);
                });
                self.pin_sync.with(|map| {
                    map.retain(|_, st| st.channel_id != channel_id);
                });
                self.ws_pin_state_seq.with(|map| {
                    map.retain(|_, (cid, _, _)| *cid != channel_id);
                });
                let purge_seq = crate::local_cache::next_cache_op_seq();
                self.channel_purge_seq.with(|m| {
                    let e = m.entry(channel_id).or_insert(0);
                    *e = (*e).max(purge_seq);
                });
                let cur_ws = self.active_workspace_id.get_untracked();
                purge_channel_from_persistent_snapshots(channel_id, (!cur_ws.is_nil()).then_some(cur_ws));
                crate::local_cache::purge_cached_channel_at(channel_id, purge_seq);
                crate::local_cache::purge_channel_from_cached_categories_at(cur_ws, channel_id, purge_seq);
                let is_active_ch = self.active_channel_id.get_untracked() == channel_id;
                if is_active_ch {
                    self.clear_active_channel_ephemeral_state(Some(channel_id));
                    self.active_channel_id.set(Uuid::nil());
                }
                self.close_channel_scoped_overlay(Some(channel_id), &removed_ids, &removed_file_ids, is_active_ch);
            });
        }
        pub fn purge_channel_state(self, channel_id: Uuid) {
            let was_active = self.active_channel_id.get_untracked() == channel_id;
            let in_current_list = self.channels.with_untracked(|chs| chs.iter().any(|c| c.id == channel_id));
            let mut next_first = None;
            batch(|| {
                if in_current_list {
                    self.channels.update(|chs| { chs.retain(|c| c.id != channel_id); next_first = chs.first().map(|c| c.id); });
                }
                self.purge_channel_data(channel_id);
            });
            if was_active {
                if let Some(fid) = next_first {
                    self.select_channel_auto(fid);
                } else {
                    self.mobile_chat_open.set(false);
                    self.persist_boot_snapshot();
                }
            }
        }
        /// Removes a direct channel only from the visible sidebar/navigation lists
        /// while preserving local drafts, pending outbox entries, and cached history
        /// so reopening the DM (or receiving a new message) seamlessly restores them.
        pub(crate) fn hide_direct_channel_sidebar_data(self, channel_id: Uuid) {
            batch(|| {
                if self.channel_categories.with_untracked(|cats| {
                    cats.iter().any(|c| c.channel_ids.contains(&channel_id))
                }) {
                    self.channel_categories.update(|cats| {
                        for cat in cats {
                            cat.channel_ids.retain(|id| *id != channel_id);
                        }
                    });
                }
                self.known_workspace_channels.with(|m| {
                    for set in m.values_mut() {
                        set.remove(&channel_id);
                    }
                });
                self.last_active_channels.with(|m| {
                    m.retain(|_, cid| *cid != channel_id);
                });
                let hide_seq = crate::local_cache::next_cache_op_seq();
                let cur_ws = self.active_workspace_id.get_untracked();
                if !self.local_demo_active.get_untracked() {
                    purge_channel_from_persistent_snapshots(
                        channel_id,
                        (!cur_ws.is_nil()).then_some(cur_ws),
                    );
                    crate::local_cache::hide_cached_channel_at(channel_id, hide_seq);
                    crate::local_cache::purge_channel_from_cached_categories_at(
                        cur_ws,
                        channel_id,
                        hide_seq,
                    );
                }
                let is_active_ch = self.active_channel_id.get_untracked() == channel_id;
                self.discard_stashed_channel_attachments(channel_id);
                if is_active_ch {
                    if self.editing_message_id.get_untracked().is_some() {
                        self.cancel_editing_in_composer();
                    }
                    // Flush any unsent composer typing into the preserved DM draft before
                    // clearing active-channel ephemeral state so multi-device hides never
                    // lose in-progress input.
                    let cur_draft = self.composer_draft.get_untracked();
                    if !cur_draft.trim().is_empty() {
                        self.sync_channel_draft_preview(channel_id, &cur_draft, Utc::now());
                        if !self.local_demo_active.get_untracked() {
                            crate::local_cache::persist_local_draft(
                                channel_id,
                                cur_draft,
                                self.composer_mentions.get_untracked(),
                            );
                        }
                    }
                    self.clear_active_channel_ephemeral_state(Some(channel_id));
                    self.active_channel_id.set(Uuid::nil());
                }
                self.close_channel_scoped_overlay(
                    Some(channel_id),
                    &HashSet::new(),
                    &HashSet::new(),
                    is_active_ch,
                );
            });
        }
        pub fn hide_direct_channel_local(self, channel_id: Uuid) {
            let was_active = self.active_channel_id.get_untracked() == channel_id;
            let is_compact = self.viewport_flags_memo.get_untracked().is_compact_shell;
            let in_current_list = self
                .channels
                .with_untracked(|chs| chs.iter().any(|c| c.id == channel_id));
            let mut next_first = None;
            batch(|| {
                if in_current_list {
                    self.channels.update(|chs| {
                        chs.retain(|c| c.id != channel_id);
                        next_first = chs.first().map(|c| c.id);
                    });
                }
                self.hide_direct_channel_sidebar_data(channel_id);
            });
            if was_active {
                if is_compact {
                    batch(|| {
                        self.right_panel.set(RightPanel::None);
                        self.pad_sidebar_drawer_open.set(false);
                        self.mobile_chat_open.set(false);
                    });
                    if let Some(fid) = next_first {
                        self.select_channel_auto(fid);
                    }
                    self.persist_boot_snapshot();
                } else if let Some(fid) = next_first {
                    self.select_channel_auto(fid);
                } else {
                    self.mobile_chat_open.set(false);
                    self.persist_boot_snapshot();
                }
            }
        }
        pub fn exit_direct_channel_local(self, channel_id: Uuid) {
            let was_active = self.active_channel_id.get_untracked() == channel_id;
            let is_compact = self.viewport_flags_memo.get_untracked().is_compact_shell;
            self.purge_channel_state(channel_id);
            if was_active && is_compact {
                batch(|| {
                    self.right_panel.set(RightPanel::None);
                self.pad_sidebar_drawer_open.set(false);
                    self.mobile_chat_open.set(false);
                });
            }
        }
        pub fn prune_cleared_channel_messages_local(self, channel_id: Uuid, cleared_before_seq: i64) {
            if cleared_before_seq <= 0 {
                return;
            }
            batch(|| {
                let mut removed_ids = HashSet::new();
                let mut removed_meta_keys = HashSet::new();
                let mut removed_file_ids = HashSet::new();
                for sig in [
                    self.messages,
                    self.pinned_items,
                    self.saved_items,
                    self.later_items,
                    self.mentions_list,
                    self.threads_list,
                    self.search_results,
                ] {
                    if sig.with_untracked(|list| {
                        let mut found = false;
                        for m in list.iter().filter(|m| {
                            m.channel_id == channel_id
                                && !m.pending_outbox
                                && m.seq <= cleared_before_seq
                        }) {
                            removed_ids.insert(m.id);
                            removed_meta_keys.insert(m.id);
                            removed_meta_keys.insert(m.stable_key());
                            if let Some(ck) = m.client_key {
                                removed_meta_keys.insert(ck);
                            }
                            for a in &m.attachments {
                                removed_file_ids.insert(a.id);
                            }
                            found = true;
                        }
                        found
                    }) {
                        sig.update(|list| {
                            list.retain(|m| {
                                m.channel_id != channel_id
                                    || m.pending_outbox
                                    || m.seq > cleared_before_seq
                            });
                        });
                    }
                }
                if !removed_ids.is_empty() {
                    for sig in [self.saved_ids, self.later_ids] {
                        if sig.with_untracked(|s| removed_ids.iter().any(|id| s.contains(id))) {
                            sig.update(|s| s.retain(|id| !removed_ids.contains(id)));
                        }
                    }
                    if self.mentions_meta.with_untracked(|m| removed_ids.iter().any(|id| m.contains_key(id))) {
                        self.mentions_meta.update(|m| { for id in &removed_ids { m.remove(id); } });
                    }
                    if self.later_meta.with_untracked(|m| removed_ids.iter().any(|id| m.contains_key(id))) {
                        self.later_meta.update(|m| { for id in &removed_ids { m.remove(id); } });
                    }
                    if self.saved_meta.with_untracked(|m| removed_ids.iter().any(|id| m.contains_key(id))) {
                        self.saved_meta.update(|m| { for id in &removed_ids { m.remove(id); } });
                    }
                    if self.pinned_meta.with_untracked(|m| removed_ids.iter().any(|id| m.contains_key(id))) {
                        self.pinned_meta.update(|m| { for id in &removed_ids { m.remove(id); } });
                    }
                    if self.threads_meta.with_untracked(|m| removed_ids.iter().any(|id| m.contains_key(id))) {
                        self.threads_meta.update(|m| { for id in &removed_ids { m.remove(id); } });
                    }
                    if self.followed_thread_ids.with_untracked(|s| removed_ids.iter().any(|id| s.contains(id))) {
                        self.followed_thread_ids.update(|s| s.retain(|id| !removed_ids.contains(id)));
                    }
                    if self.thread_unread_counts.with_untracked(|m| removed_ids.iter().any(|id| m.contains_key(id))) {
                        self.thread_unread_counts.update(|m| { for id in &removed_ids { m.remove(id); } });
                    }
                    self.thread_read_sync.with(|m| {
                        for id in &removed_ids {
                            m.remove(id);
                        }
                    });
                    self.workspace_files.with_untracked(|list| {
                        for f in list {
                            if f.channel_id == Some(channel_id)
                                && f.message_id.is_some_and(|mid| removed_ids.contains(&mid))
                            {
                                removed_file_ids.insert(f.id);
                            }
                        }
                    });
                    retain_vec_if(self.workspace_files, |f| {
                        f.channel_id != Some(channel_id)
                            || f.message_id.is_none_or(|mid| !removed_ids.contains(&mid))
                    });
                    if self.active_thread_root_id.get_untracked().is_some_and(|rid| removed_ids.contains(&rid)) {
                        self.discard_composer_attachments_and_uploads(ComposerScope::Thread);
                        self.active_thread_root_id.set(None);
                        if self.right_panel.get_untracked() == RightPanel::Thread {
                            self.right_panel.set(RightPanel::None);
                self.pad_sidebar_drawer_open.set(false);
                        }
                    }
                    self.discard_stashed_thread_attachments_for_roots(&removed_ids);
                    if self.reply_targets.with_untracked(|m| m.get(&channel_id).is_some_and(|q| removed_ids.contains(&q.message_id))) {
                        self.reply_targets.update(|m| { m.remove(&channel_id); });
                    }
                    if self.channel_scroll_anchors.with_untracked(|m| m.get(&channel_id).is_some_and(|aid| removed_ids.contains(aid))) {
                        self.channel_scroll_anchors.update(|m| { m.remove(&channel_id); });
                    }
                    if self.first_unread_message_id.get_untracked().is_some_and(|fid| removed_ids.contains(&fid)) {
                        self.first_unread_message_id.set(None);
                    }
                    if self.scroll_to_message_request.get_untracked().is_some_and(|sid| removed_ids.contains(&sid)) {
                        self.scroll_to_message_request.set(None);
                    }
                    self.close_channel_scoped_overlay(None, &removed_ids, &removed_file_ids, false);
                    self.prune_message_metadata_maps(&removed_meta_keys);
                    if !removed_file_ids.is_empty() {
                        crate::live_api_ext::evict_cached_media_for_file_ids(
                            removed_file_ids.into_iter().collect(),
                        );
                    }
                }
                self.reset_cleared_channel_view_state(channel_id);
                let cur_ws = self.active_workspace_id.get_untracked();
                scrub_channel_preview_in_persistent_snapshots(
                    channel_id,
                    Some(cleared_before_seq),
                    None,
                    (!cur_ws.is_nil()).then_some(cur_ws),
                );
                crate::local_cache::clear_cached_channel_messages_up_to(channel_id, cleared_before_seq);
            });
        }
        fn reset_cleared_channel_view_state(self, channel_id: Uuid) {
            self.channel_scroll_anchors.update(|m| {
                m.remove(&channel_id);
            });
            if self.active_channel_id.get_untracked() == channel_id {
                self.show_scroll_to_bottom.set(false);
                self.unread_below_count.set(0);
                self.first_unread_message_id.set(None);
                self.pending_unread_read_seq.set(None);
                self.scroll_to_message_request.set(None);
                self.scroll_to_bottom_animate.set(false);
                self.channel_open_seq
                    .set(self.channel_open_seq.get_untracked().wrapping_add(1));
            }
        }
        pub fn clear_channel_history_local(
            self,
            channel_id: Uuid,
            cleared_before_seq: i64,
            last_read_seq: i64,
        ) {
            let eff_clear = cleared_before_seq.max(0);
            let eff_read = last_read_seq.max(eff_clear);
            batch(|| {
                update_vec_item(self.channels, |c| c.id == channel_id, |c| {
                    c.cleared_before_seq = c.cleared_before_seq.max(eff_clear);
                    c.last_read_seq = c.last_read_seq.max(eff_read);
                    if c.last_seq <= c.cleared_before_seq {
                        c.unread_count = 0;
                        c.mention_count = 0;
                        c.pinned_count = 0;
                        c.last_message_preview = None;
                        c.last_message_at = None;
                    } else if c
                        .last_message_preview
                        .as_ref()
                        .is_some_and(|p| p.seq <= c.cleared_before_seq)
                    {
                        c.last_message_preview = None;
                    }
                });
                if eff_read > 0 {
                    self.channel_read_sync.with(|m| {
                        let e = m.entry(channel_id).or_default();
                        if eff_read > e.confirmed_seq {
                            e.confirmed_seq = eff_read;
                        }
                        if e.inflight_seq <= e.confirmed_seq {
                            e.inflight_seq = 0;
                        }
                        if e.failed_seq <= e.confirmed_seq {
                            e.failed_seq = 0;
                        }
                    });
                }
                if eff_clear > 0 {
                    self.prune_cleared_channel_messages_local(channel_id, eff_clear);
                } else {
                    self.reset_cleared_channel_view_state(channel_id);
                }
            });
            self.persist_boot_snapshot();
        }
        pub(crate) fn resolved_regular_channel_stubs(self) -> Vec<(ChannelCategoryItem, Vec<ChannelStubTuple>)> {
            let (raw_cats, collapsed_ids, channels_expanded) = (self.channel_categories.get(), self.collapsed_category_ids.get(), self.channels_expanded.get());
            let (mut ch_map, reg_order) = self.channels.with(|all| {
                let (mut map, mut order) = (HashMap::with_capacity(all.len()), Vec::with_capacity(all.len()));
                for c in all.iter().filter(|c| !c.is_direct()) {
                    order.push(c.id);
                    map.insert(c.id, (c.id, c.name.clone(), c.kind.clone()));
                }
                (map, order)
            });
            let mut sections: Vec<ChannelCategoryItem> = raw_cats.into_iter().filter(|c| c.kind != "direct").collect();
            if !sections.iter().any(|c| c.kind == "channels") {
                sections.push(ChannelCategoryItem {
                    id: LOCAL_DEFAULT_CHANNELS_CATEGORY_ID, name: "Channels".into(), kind: "channels".into(),
                    name_is_default: true, channel_ids: Vec::new(), collapsed: !channels_expanded,
                });
            }
            let mut resolved = Vec::with_capacity(sections.len());
            for mut cat in sections {
                let (mut items, mut ids) = (Vec::with_capacity(cat.channel_ids.len()), Vec::with_capacity(cat.channel_ids.len()));
                for &cid in &cat.channel_ids { if let Some(ch) = ch_map.remove(&cid) { ids.push(cid); items.push(ch); } }
                cat.collapsed = if cat.id == LOCAL_DEFAULT_CHANNELS_CATEGORY_ID { !channels_expanded } else { cat.collapsed || collapsed_ids.contains(&cat.id) };
                cat.channel_ids = ids;
                resolved.push((cat, items));
            }
            if let Some((def_cat, def_items)) = resolved.iter_mut().find(|(c, _)| c.kind == "channels") {
                for cid in reg_order { if let Some(ch) = ch_map.remove(&cid) { def_cat.channel_ids.push(cid); def_items.push(ch); } }
            }
            resolved
        }
        pub(crate) fn resolved_dm_stubs(self) -> (Uuid, Vec<ChannelStubTuple>) {
            let (direct_id, direct_ids) = self.channel_categories.with(|cats| {
                cats.iter().find(|c| c.kind == "direct").map_or_else(|| (LOCAL_DEFAULT_DIRECT_CATEGORY_ID, Vec::new()), |c| (c.id, c.channel_ids.clone()))
            });
            let (mut dm_map, dm_order) = self.channels.with(|all| {
                let (mut map, mut order) = (HashMap::new(), Vec::new());
                for c in all.iter().filter(|c| c.is_direct()) {
                    order.push(c.id);
                    map.insert(c.id, (c.id, c.name.clone(), c.kind.clone()));
                }
                (map, order)
            });
            let mut ordered = Vec::with_capacity(dm_order.len());
            for cid in direct_ids.into_iter().chain(dm_order) { if let Some(dm) = dm_map.remove(&cid) { ordered.push(dm); } }
            (direct_id, ordered)
        }
        pub fn resolved_regular_channel_sections(self) -> Vec<(ChannelCategoryItem, Vec<ChannelItem>)> {
            let (raw_cats, collapsed_ids, channels_expanded) = (self.channel_categories.get(), self.collapsed_category_ids.get(), self.channels_expanded.get());
            let (mut ch_map, reg_order) = self.channels.with(|all| {
                let (mut map, mut order) = (HashMap::with_capacity(all.len()), Vec::with_capacity(all.len()));
                for c in all.iter().filter(|c| !c.is_direct()) { order.push(c.id); map.insert(c.id, c.clone()); }
                (map, order)
            });
            let mut sections: Vec<ChannelCategoryItem> = raw_cats.into_iter().filter(|c| c.kind != "direct").collect();
            if !sections.iter().any(|c| c.kind == "channels") {
                sections.push(ChannelCategoryItem {
                    id: LOCAL_DEFAULT_CHANNELS_CATEGORY_ID, name: "Channels".into(), kind: "channels".into(),
                    name_is_default: true, channel_ids: Vec::new(), collapsed: !channels_expanded,
                });
            }
            let mut resolved = Vec::with_capacity(sections.len());
            for mut cat in sections {
                let (mut items, mut ids) = (Vec::with_capacity(cat.channel_ids.len()), Vec::with_capacity(cat.channel_ids.len()));
                for &cid in &cat.channel_ids { if let Some(ch) = ch_map.remove(&cid) { ids.push(cid); items.push(ch); } }
                cat.collapsed = if cat.id == LOCAL_DEFAULT_CHANNELS_CATEGORY_ID { !channels_expanded } else { cat.collapsed || collapsed_ids.contains(&cat.id) };
                cat.channel_ids = ids;
                resolved.push((cat, items));
            }
            if let Some((def_cat, def_items)) = resolved.iter_mut().find(|(c, _)| c.kind == "channels") {
                for cid in reg_order { if let Some(ch) = ch_map.remove(&cid) { def_cat.channel_ids.push(cid); def_items.push(ch); } }
            }
            resolved
        }
        pub fn resolved_dm_section(self) -> (Uuid, Vec<ChannelItem>) {
            let (direct_id, direct_ids) = self.channel_categories.with(|cats| {
                cats.iter().find(|c| c.kind == "direct").map_or_else(|| (LOCAL_DEFAULT_DIRECT_CATEGORY_ID, Vec::new()), |c| (c.id, c.channel_ids.clone()))
            });
            let (mut dm_map, dm_order) = self.channels.with(|all| {
                let (mut map, mut order) = (HashMap::new(), Vec::new());
                for c in all.iter().filter(|c| c.is_direct()) { order.push(c.id); map.insert(c.id, c.clone()); }
                (map, order)
            });
            let mut ordered = Vec::with_capacity(dm_order.len());
            for cid in direct_ids.into_iter().chain(dm_order) { if let Some(dm) = dm_map.remove(&cid) { ordered.push(dm); } }
            (direct_id, ordered)
        }
        /// Regular channels flattened in canonical sidebar category order.
        pub fn ordered_regular_channels(self) -> Vec<ChannelItem> {
            self.resolved_regular_channel_sections()
                .into_iter()
                .flat_map(|(_, items)| items)
                .collect()
        }
        /// Canonical `(channels, direct_messages)` ordering used across every picker,
        /// filter menu, search dropdown, and exceptions list: all regular channels
        /// strictly precede all direct messages, preserving sidebar category order.
        pub fn ordered_channels_and_dms(self) -> (Vec<ChannelItem>, Vec<ChannelItem>) {
            let channels = self.ordered_regular_channels();
            let (_, dms) = self.resolved_dm_section();
            (channels, dms)
        }
        /// Single-list canonical order with every regular channel strictly before every DM.
        pub fn ordered_channels_then_dms(self) -> Vec<ChannelItem> {
            let (mut channels, dms) = self.ordered_channels_and_dms();
            channels.extend(dms);
            channels
        }
        /// Sidebar rank lookup `(group, index)` where regular channels are group `0`
        /// and direct messages are group `1`, preserving canonical sidebar order.
        pub(crate) fn channel_sort_ranks(self) -> HashMap<Uuid, (u8, usize)> {
            let (channels, dms) = self.ordered_channels_and_dms();
            let mut ranks = HashMap::with_capacity(channels.len() + dms.len());
            for (idx, c) in channels.into_iter().enumerate() {
                ranks.insert(c.id, (0u8, idx));
            }
            for (idx, c) in dms.into_iter().enumerate() {
                ranks.insert(c.id, (1u8, idx));
            }
            ranks
        }
        /// Case-insensitive + Mandarin Pinyin channel/DM matcher (checks name, topic,
        /// and direct-message participant display names).
        pub(crate) fn channel_matches_query(ch: &ChannelItem, query_lower: &str) -> bool {
            if query_lower.is_empty() {
                return true;
            }
            if ch.name.to_lowercase().contains(query_lower)
                || ch.topic.to_lowercase().contains(query_lower)
                || oarchat_i18n::pinyin::match_pinyin(&ch.name, query_lower).is_some()
            {
                return true;
            }
            ch.participants.iter().any(|p| {
                p.display_name.to_lowercase().contains(query_lower)
                    || oarchat_i18n::pinyin::match_pinyin(&p.display_name, query_lower).is_some()
            })
        }
        /// Resolves `(peer_user_id, peer_avatar_url)` for a 1:1 direct message channel.
        pub(crate) fn dm_peer_avatar_info(self, ch: &ChannelItem) -> (Option<Uuid>, Option<String>) {
            if !ch.is_direct() || ch.is_group_direct() {
                return (None, None);
            }
            let me_id = self.current_user_id.get_untracked();
            let me_name = self.current_user_name.get_untracked();
            let is_self = |uid: Uuid, dname: &str| {
                me_id.is_some_and(|id| id == uid)
                    || (me_id.is_none()
                        && !me_name.trim().is_empty()
                        && dname.trim().eq_ignore_ascii_case(me_name.trim()))
            };
            let single_part = ch
                .participants
                .iter()
                .find(|p| !is_self(p.id, &p.display_name))
                .map(|p| (p.id, p.avatar_url.clone()));
            let single_id = single_part.as_ref().map(|(id, _)| *id);
            let mem = self.member_index_memo.with_untracked(|ix| {
                single_id
                    .and_then(|id| ix.by_id(id))
                    .or_else(|| ix.by_name(&ch.name))
                    .map(|m| (m.id, m.avatar_url.clone()))
            });
            let uid = mem.as_ref().map(|m| m.0).or(single_id);
            let av = mem
                .and_then(|m| m.1)
                .or_else(|| single_part.and_then(|(_, a)| a));
            (uid, av)
        }
        pub fn materialize_channel_categories(self) -> Vec<ChannelCategoryItem> {
            let mut cats: Vec<ChannelCategoryItem> = self.resolved_regular_channel_sections().into_iter().map(|(cat, _)| cat).collect();
            let (direct_id, dms) = self.resolved_dm_section();
            let dm_ids: Vec<Uuid> = dms.into_iter().map(|d| d.id).collect();
            let direct_cat = match self.channel_categories.with(|raw| raw.iter().find(|c| c.kind == "direct").cloned()) {
                Some(mut c) => { c.channel_ids = dm_ids; c }
                None => ChannelCategoryItem { id: direct_id, name: "Direct messages".into(), kind: "direct".into(), name_is_default: true, channel_ids: dm_ids, collapsed: !self.dms_expanded.get() },
            };
            cats.push(direct_cat);
            cats
        }
        fn merge_messages_with_live(self, mut base: Vec<Option<ChatMessageItem>>, filter: impl Fn(&ChatMessageItem) -> bool, include: impl Fn(&ChatMessageItem) -> bool) -> Vec<ChatMessageItem> {
            let mut idx_map: HashMap<Uuid, usize> = base.iter().enumerate().filter_map(|(i, m)| m.as_ref().map(|x| (x.id, i))).collect();
            self.messages.with(|all| {
                for m in all.iter().filter(|m| filter(m)) {
                    if include(m) {
                        if let Some(&slot) = idx_map.get(&m.id) { base[slot] = Some(m.clone()); }
                        else { idx_map.insert(m.id, base.len()); base.push(Some(m.clone())); }
                    } else if let Some(&slot) = idx_map.get(&m.id) { base[slot] = None; }
                }
            });
            base.into_iter().flatten().collect()
        }
        fn apply_sidebar_snapshot_to_active_workspace(
            self,
            uid: Uuid,
            workspace_id: Uuid,
            base_url: &str,
            ws_snap: WorkspaceSidebarSnapshot,
        ) -> Uuid {
            let compact_notify = load_workspace_notify_levels(uid, workspace_id, base_url);
            let channels: Vec<ChannelItem> = ws_snap
                .channels
                .iter()
                .filter(|dto| !self.is_channel_currently_purged(dto.id))
                .map(|dto| {
                    let mut item = live_api::channel_from_dto(dto, Some(uid));
                    if let Some(lv) = compact_notify
                        .as_ref()
                        .and_then(|m| m.get(&item.id))
                        .or_else(|| ws_snap.notify_levels.get(&item.id))
                    {
                        item.notify_level = lv.clone();
                    }
                    item
                })
                .collect();
            let live_ids: HashSet<Uuid> = channels.iter().map(|c| c.id).collect();
            let remembered = self
                .last_active_channels
                .with(|m| m.get(&workspace_id).copied());
            let active_cid = remembered
                .filter(|cid| live_ids.contains(cid))
                .or_else(|| {
                    channels
                        .iter()
                        .find(|c| c.is_default)
                        .or_else(|| channels.first())
                        .map(|c| c.id)
                })
                .unwrap_or_default();
            let collapsed = self.collapsed_category_ids.get_untracked();
            let mut snap_cats = ws_snap.categories;
            for cat in &mut snap_cats {
                cat.channel_ids
                    .retain(|cid| live_ids.contains(cid) && !self.is_channel_currently_purged(*cid));
            }
            let cats = category_items_from_dtos(snap_cats, &collapsed);
            if !cats.is_empty() {
                if let Some(def_ch) = cats.iter().find(|c| c.kind == "channels") {
                    self.channels_expanded.set(!def_ch.collapsed);
                }
                if let Some(def_dm) = cats.iter().find(|c| c.kind == "direct") {
                    self.dms_expanded.set(!def_dm.collapsed);
                }
                self.channel_categories.set(cats);
            }
            if !channels.is_empty() {
                let known: HashSet<Uuid> = channels.iter().map(|c| c.id).collect();
                if self
                    .external_channel_unread_counts
                    .with_untracked(|ext| known.iter().any(|cid| ext.contains_key(cid)))
                {
                    self.external_channel_unread_counts.update(|ext| {
                        ext.retain(|cid, _| !known.contains(cid));
                    });
                }
                self.known_workspace_channels.with(|m| {
                    m.insert(workspace_id, known);
                });
                self.channels.set(channels);
            }
            if !active_cid.is_nil() {
                self.active_channel_id.set(active_cid);
            }
            active_cid
        }
        pub fn switch_workspace(self, workspace_id: Uuid) {
            self.switch_workspace_with_origin(workspace_id, true);
        }
        pub(crate) fn switch_workspace_auto(self, workspace_id: Uuid) {
            self.switch_workspace_with_origin(workspace_id, false);
        }
        fn switch_workspace_with_origin(self, workspace_id: Uuid, user_initiated: bool) {
            if user_initiated {
                let nav_seq = crate::local_cache::next_cache_op_seq();
                self.latest_invite_req_seq.with(|latest| *latest = (*latest).max(nav_seq));
                self.pending_invite_switch.with(|slot| {
                    if slot.is_some_and(|(wid, _)| wid != workspace_id) {
                        *slot = None;
                    }
                });
                self.pending_notification_jump.with(|slot| {
                    if slot.is_some_and(|(wid, _, _, _)| wid != workspace_id) {
                        *slot = None;
                    }
                });
                self.pending_support_deep_link.with(|slot| {
                    if slot.is_some_and(|(wid, _)| wid != workspace_id) {
                        *slot = None;
                    }
                });
            }
            if self.active_workspace_id.get_untracked() == workspace_id {
                self.support.dismiss_all_popovers();
                self.support.mobile_chat_open.set(false);
                self.monitor.mobile_node_open.set(false);
                self.monitor.close_modal();
                self.monitor.dismiss_popovers();
                self.analytics.close_modal();
                self.analytics.dismiss_popovers();
                self.issues.reset_mobile_nav();
                self.apps_search_query.set(String::new());
                self.apps_category_filter.set(WorkspaceAppCategory::All);
                self.active_workspace_app.set(None);
                self.rail_view.set(RailView::Home);
                return;
            }
            self.flush_prev_channel_draft(self.active_channel_id.get_untracked(), false);
            // Flush any debounced/in-flight notebook edits and Markdown source draft into
            // encrypted local cache + persisted offline queue BEFORE switching workspaces (#2).
            crate::notebook_api::flush_dirty_notes_before_lock(self);
            let mut async_sidebar_miss: Option<(Uuid, String, String)> = None;
            let seeded_ch = batch(|| {
                self.active_workspace_id.set(workspace_id);
                self.active_workspace_app.set(None);
                self.monitor.mobile_node_open.set(false);
                self.apps_search_query.set(String::new());
                self.apps_category_filter.set(WorkspaceAppCategory::All);
                self.rail_view.set(RailView::Home);
                self.clear_active_workspace_view_state();
                if let Some(name) = self.workspaces.with_untracked(|ws| ws.iter().find(|w| w.id == workspace_id).map(|w| w.name.clone())) {
                    self.rename_workspace_input.set(name);
                }
                let mut active_cid = Uuid::nil();
                if self.live_mode.get_untracked()
                    && let Some(uid) = self.current_user_id.get_untracked()
                {
                    let base_url = self.api_base_url.get_untracked();
                    let ws_snap_opt = if cfg!(all(not(test), not(target_arch = "wasm32"))) {
                        match load_workspace_sidebar_snapshot_cached(uid, workspace_id, &base_url) {
                            Some(s) => Some(s),
                            None => {
                                if let Some(raw) = read_workspace_sidebar_snapshot_raw(workspace_id) {
                                    async_sidebar_miss = Some((uid, base_url.clone(), raw));
                                }
                                None
                            }
                        }
                    } else {
                        load_workspace_sidebar_snapshot(uid, workspace_id, &base_url)
                    };
                    if let Some(ws_snap) = ws_snap_opt {
                        active_cid = self.apply_sidebar_snapshot_to_active_workspace(
                            uid,
                            workspace_id,
                            &base_url,
                            ws_snap,
                        );
                    }
                }
                active_cid
            });
            #[cfg(target_arch = "wasm32")]
            let _ = async_sidebar_miss;
            #[cfg(not(target_arch = "wasm32"))]
            if let Some((uid, base_url, raw)) = async_sidebar_miss {
                let sgen = crate::local_cache::current_session_generation();
                let cgen = sidebar_snap_clear_gen();
                let expected_origin = normalize_api_origin(&base_url);
                crate::live_api::spawn_app(async move {
                    let decoded = nsh_core::prelude::blocking(move || {
                        decode_workspace_sidebar_snapshot_raw(
                            uid,
                            workspace_id,
                            &expected_origin,
                            &raw,
                        )
                    })
                    .await
                    .ok()
                    .flatten();
                    let Some(ws_snap) = decoded else { return };
                    insert_prewarmed_sidebar_snapshots(cgen, vec![ws_snap.clone()]);
                    if crate::local_cache::current_session_generation() != sgen
                        || self.current_user_id.get_untracked() != Some(uid)
                        || self.active_workspace_id.get_untracked() != workspace_id
                        || !self.channels.with_untracked(Vec::is_empty)
                    {
                        return;
                    }
                    let seeded = batch(|| {
                        self.apply_sidebar_snapshot_to_active_workspace(
                            uid,
                            workspace_id,
                            &base_url,
                            ws_snap,
                        )
                    });
                    if !seeded.is_nil() {
                        crate::local_cache::hydrate_cached_channel_messages(self, seeded);
                        crate::local_cache::load_local_draft(self, seeded);
                    }
                    let _ = self.consume_pending_notification_jump_if_ready();
                });
            }
            self.persist_boot_snapshot();
            if !seeded_ch.is_nil() {
                crate::local_cache::hydrate_cached_channel_messages(self, seeded_ch);
                crate::local_cache::load_local_draft(self, seeded_ch);
            }
            live_api::hydrate_active_workspace(self);
            if self.live_mode.get_untracked()
                && (self.rail_view.get_untracked() == RailView::Notebook
                    || self.right_panel.get_untracked() == RightPanel::ChannelNotebook
                    || self.notebook.is_unlocked_untracked())
            {
                crate::notebook_api::hydrate_notebook(self);
            }
        }
        pub fn mention_meta_for(self, message_id: Uuid) -> Option<MentionMeta> {
            self.mentions_meta.with(|m| m.get(&message_id).cloned())
        }
        pub fn mention_is_unread(self, msg: &ChatMessageItem) -> bool {
            if let Some(meta) = self.mentions_meta.with(|m| m.get(&msg.id).cloned()) {
                return meta.unread;
            }
            self.channels.with(|chs| {
                chs.iter()
                    .find(|c| c.id == msg.channel_id)
                    .is_some_and(|ch| msg.seq > ch.last_read_seq || (msg.seq == 0 && ch.mention_count > 0))
            })
        }
        pub fn mark_channel_mentions_read_local(self, channel_id: Uuid, last_read_seq: i64) {
            let ch_last_seq = self.channels.with_untracked(|chs| {
                chs.iter().find(|c| c.id == channel_id).map_or(0, |c| c.last_seq)
            });
            let _ = self.mark_channel_mentions_read_up_to_local(
                channel_id,
                last_read_seq,
                ch_last_seq == 0 || last_read_seq >= ch_last_seq,
            );
        }
        /// Marks mentions in `channel_id` with `seq <= last_read_seq` read locally and
        /// returns `(newly_marked_count, remaining_unread_count)`. When `include_zero_seq`
        /// is `false`, partial high-water mark reads never clear unrelated `seq == 0` items.
        pub(crate) fn mark_channel_mentions_read_up_to_local(
            self,
            channel_id: Uuid,
            last_read_seq: i64,
            include_zero_seq: bool,
        ) -> (u32, u32) {
            let (to_mark, remaining_ids): (Vec<Uuid>, Vec<Uuid>) =
                self.mentions_list.with_untracked(|list| {
                    let mut mark = Vec::new();
                    let mut rem = Vec::new();
                    for m in list.iter().filter(|m| m.channel_id == channel_id) {
                        let covered = (m.seq > 0 && m.seq <= last_read_seq)
                            || (m.seq == 0 && include_zero_seq);
                        if covered {
                            mark.push(m.id);
                        } else {
                            rem.push(m.id);
                        }
                    }
                    (mark, rem)
                });
            let ch_name = self.channels.with_untracked(|chs| {
                chs.iter().find(|c| c.id == channel_id).map(|c| c.name.clone()).unwrap_or_default()
            });
            let newly_marked = self.mentions_meta.with_untracked(|meta| {
                to_mark
                    .iter()
                    .filter(|id| meta.get(id).is_none_or(|e| e.unread))
                    .count() as u32
            });
            if newly_marked > 0 {
                self.mentions_meta.update(|meta| {
                    for id in &to_mark {
                        meta.entry(*id)
                            .and_modify(|e| e.unread = false)
                            .or_insert_with(|| MentionMeta {
                                channel_name: ch_name.clone(),
                                unread: false,
                            });
                    }
                });
            }
            let remaining_unread = self.mentions_meta.with_untracked(|meta| {
                remaining_ids
                    .iter()
                    .filter(|id| meta.get(id).is_none_or(|e| e.unread))
                    .count() as u32
            });
            (newly_marked, remaining_unread)
        }
        pub fn jump_to_message(self, channel_id: Uuid, message_id: Uuid) {
            let is_compact = self.viewport_flags_memo.get_untracked().is_compact_shell;
            let on_active_chat = self.active_channel_id.get_untracked() == channel_id
                && self.rail_view.get_untracked() == RailView::Home
                && (!is_compact || self.mobile_chat_open.get_untracked());
            if on_active_chat
                && self.right_panel.get_untracked() == RightPanel::Thread
                && let Some(root_id) = self.active_thread_root_id.get_untracked()
                && (root_id == message_id
                    || self.messages.with_untracked(|all| {
                        all.iter()
                            .any(|m| m.id == message_id && m.parent_id == Some(root_id))
                    }))
            {
                batch(|| {
                    self.support.dismiss_all_popovers();
                    self.support.mobile_chat_open.set(false);
                    set_defaults!(
                        self.overlay, self.command_palette_open,
                        self.settings_open, self.mobile_settings_detail_open, self.mobile_settings_direct_detail,
                        self.workspace_menu_open, self.channel_notify_menu_open,
                        self.context_menu_message_id, self.image_context_menu_key, self.link_context_menu_key, self.reaction_picker_anchor,
                    );
                    self.invalidate_jump_context_requests();
                    self.jump_context_loading.set(None);
                    self.trigger_message_highlight(message_id);
                    self.thread_scroll_to_message_request.set(Some(message_id));
                    if root_id == message_id && !is_compact {
                        self.scroll_to_message_request.set(Some(root_id));
                    }
                });
                return;
            }
            let (parent_root, msg_seq) = [
                self.messages,
                self.saved_items,
                self.later_items,
                self.mentions_list,
                self.pinned_items,
                self.search_results,
                self.threads_list,
            ]
            .into_iter()
            .find_map(|sig| {
                sig.with_untracked(|items| {
                    items
                        .iter()
                        .find(|m| m.id == message_id)
                        .map(|m| (m.parent_id, m.seq))
                })
            })
            .unwrap_or((None, 0));
            let need_switch = self.active_channel_id.get_untracked() != channel_id;
            let mut target = message_id;
            batch(|| {
                self.support.dismiss_all_popovers();
                self.support.mobile_chat_open.set(false);
                self.dismiss_workspace_app_transient_overlays(true);
                set_defaults!(
                    self.overlay, self.command_palette_open,
                    self.settings_open, self.mobile_settings_detail_open, self.mobile_settings_direct_detail,
                    self.workspace_menu_open, self.channel_notify_menu_open,
                    self.context_menu_message_id, self.image_context_menu_key, self.link_context_menu_key, self.reaction_picker_anchor,
                );
                if need_switch {
                    self.select_channel_for_jump(channel_id);
                } else {
                    self.rail_view.set(RailView::Home);
                    self.first_unread_message_id.set(None);
                    self.pending_unread_read_seq.set(None);
                    self.channel_scroll_anchors.update(|m| {
                        m.remove(&channel_id);
                    });
                    if parent_root.is_none()
                        && self.right_panel.get_untracked() != RightPanel::None
                        && is_compact
                    {
                        self.stash_active_thread_attachments(self.active_thread_root_id.get_untracked());
                        self.right_panel.set(RightPanel::None);
                        self.pad_sidebar_drawer_open.set(false);
                        self.active_thread_root_id.set(None);
                    }
                }
                self.mobile_chat_open.set(true);
                target = match parent_root {
                    Some(root_id) => {
                        self.open_thread(root_id);
                        self.thread_scroll_to_message_request.set(Some(message_id));
                        root_id
                    }
                    None => message_id,
                };
                self.trigger_message_highlight(message_id);
                self.scroll_to_message_request.set(Some(target));
            });
            let target_in_ram = self.messages.with_untracked(|all| {
                all.iter()
                    .any(|m| m.channel_id == channel_id && m.parent_id.is_none() && m.id == target)
            });
            if !target_in_ram && self.is_live_connected_untracked() && !channel_id.is_nil() {
                let target_seq = if target == message_id && msg_seq > 0 {
                    Some(msg_seq)
                } else {
                    [self.messages, self.threads_list, self.pinned_items, self.saved_items, self.later_items, self.mentions_list, self.search_results]
                        .into_iter()
                        .find_map(|sig| sig.with_untracked(|items| items.iter().find(|m| m.id == target && m.seq > 0).map(|m| m.seq)))
                };
                live_api::fetch_message_jump_context(self, channel_id, target, target_seq);
            } else {
                // Invalidate any in-flight same-channel historical jump so an older slow
                // response can never overwrite this in-RAM jump target.
                self.invalidate_jump_context_requests();
                self.jump_context_loading.set(None);
                if self.channel_has_newer_gap.get_untracked() != Some(channel_id) {
                    crate::live_api_ext::mark_channel_read_live(self, channel_id);
                } else if msg_seq > 0 {
                    crate::live_api_ext::mark_channel_read_up_to_live(
                        self,
                        channel_id,
                        Some(msg_seq),
                    );
                }
            }
        }
        pub fn effective_current_user_id(self) -> Option<Uuid> {
            self.current_user_id.get().or_else(|| {
                let name = self.current_user_name.get();
                self.members.with(|ms| {
                    ms.iter()
                        .find(|m| m.display_name == name)
                        .map(|m| m.id)
                })
            })
        }
        pub fn effective_current_user_id_untracked(self) -> Option<Uuid> {
            self.current_user_id.get_untracked().or_else(|| {
                let name = self.current_user_name.get_untracked();
                self.members.with_untracked(|ms| {
                    ms.iter()
                        .find(|m| m.display_name == name)
                        .map(|m| m.id)
                })
            })
        }
        pub fn is_workspace_admin_or_owner(self) -> bool {
            if let Some(uid) = self.current_user_id.get()
                && let Some(role) = self
                    .member_index_memo
                    .with(|idx| idx.by_id(uid).map(|m| m.role.clone()))
            {
                return matches!(role.as_str(), "owner" | "admin");
            }
            let active_ws = self.active_workspace_id.get();
            self.workspaces.with(|ws| {
                ws.iter()
                    .find(|w| w.id == active_ws)
                    .is_some_and(|w| matches!(w.role.as_str(), "owner" | "admin"))
            })
        }
        pub fn is_workspace_guest(self) -> bool {
            if let Some(uid) = self.current_user_id.get()
                && let Some(role) = self
                    .member_index_memo
                    .with(|idx| idx.by_id(uid).map(|m| m.role.clone()))
            {
                return role == "guest";
            }
            let active_ws = self.active_workspace_id.get();
            self.workspaces.with(|ws| {
                ws.iter()
                    .find(|w| w.id == active_ws)
                    .is_some_and(|w| w.role == "guest")
            })
        }
        pub fn is_workspace_guest_untracked(self) -> bool {
            if let Some(uid) = self.current_user_id.get_untracked()
                && let Some(role) = self
                    .member_index_memo
                    .with_untracked(|idx| idx.by_id(uid).map(|m| m.role.clone()))
            {
                return role == "guest";
            }
            let active_ws = self.active_workspace_id.get_untracked();
            self.workspaces.with_untracked(|ws| {
                ws.iter()
                    .find(|w| w.id == active_ws)
                    .is_some_and(|w| w.role == "guest")
            })
        }
        pub fn open_workspace_files(self, channel_id: Option<Uuid>) {
            let prev_channel = self.files_channel_filter.get_untracked();
            let prev_mine = self.files_only_mine.get_untracked();
            let scope_changed = prev_channel != channel_id || prev_mine;
            batch(|| {
                self.workspace_menu_open.set(false);
                self.notebook.panel_editing.set(false);
                self.support.dismiss_all_popovers();
                self.support.mobile_chat_open.set(false);
                self.dismiss_workspace_app_transient_overlays(true);
                self.right_panel.set(RightPanel::None);
                self.pad_sidebar_drawer_open.set(false);
                if channel_id.is_none() {
                    self.mobile_chat_open.set(false);
                }
                self.context_menu_message_id.set(None);
                self.hover_menu_open.set(false);
                self.hovered_message_id.set(None);
                self.files_channel_filter.set(channel_id);
                self.files_only_mine.set(false);
                if scope_changed {
                    self.files_cursor_created_at.set(None);
                    self.files_cursor_id.set(None);
                    self.files_has_more.set(false);
                }
                self.rail_view.set(RailView::Files);
            });
            crate::live_api::fetch_workspace_files(self, channel_id, false, scope_changed);
        }
        pub fn visible_workspace_apps(self) -> Vec<WorkspaceAppDescriptor> {
            let is_guest = self.is_workspace_guest();
            WorkspaceAppId::ALL
                .iter()
                .map(|id| id.descriptor())
                .filter(|d| !d.restricted_from_guests || !is_guest)
                .collect()
        }
        pub fn visible_workspace_apps_untracked(self) -> Vec<WorkspaceAppDescriptor> {
            let is_guest = self.is_workspace_guest_untracked();
            WorkspaceAppId::ALL
                .iter()
                .map(|id| id.descriptor())
                .filter(|d| !d.restricted_from_guests || !is_guest)
                .collect()
        }
        pub fn has_visible_workspace_apps(self) -> bool {
            let is_guest = self.is_workspace_guest();
            WorkspaceAppId::ALL
                .iter()
                .any(|id| !id.descriptor().restricted_from_guests || !is_guest)
        }
        pub fn has_visible_workspace_apps_untracked(self) -> bool {
            let is_guest = self.is_workspace_guest_untracked();
            WorkspaceAppId::ALL
                .iter()
                .any(|id| !id.descriptor().restricted_from_guests || !is_guest)
        }
        pub fn pinned_visible_workspace_apps(self) -> Vec<WorkspaceAppDescriptor> {
            let is_guest = self.is_workspace_guest();
            self.pinned_rail_apps.with(|pinned| {
                pinned
                    .iter()
                    .map(|id| id.descriptor())
                    .filter(|d| !d.restricted_from_guests || !is_guest)
                    .collect()
            })
        }
        pub fn is_workspace_app_pinned(self, app: WorkspaceAppId) -> bool {
            self.pinned_rail_apps.with(|pinned| pinned.contains(&app))
        }
        pub fn toggle_pin_workspace_app(self, app: WorkspaceAppId) {
            let desc = app.descriptor();
            if desc.restricted_from_guests && self.is_workspace_guest_untracked() {
                return;
            }
            let mut outcome = 0u8; // 0=removed, 1=added, 2=limit
            self.pinned_rail_apps.update(|pinned| {
                if let Some(pos) = pinned.iter().position(|id| *id == app) {
                    pinned.remove(pos);
                    outcome = 0;
                } else if pinned.len() >= MAX_PINNED_RAIL_APPS {
                    outcome = 2;
                } else {
                    pinned.push(app);
                    outcome = 1;
                }
            });
            // Quiet Precision UI: auto-saving pin/unpin toggles reflect immediately on the
            // Left Rail & card pin icon without noisy toast spam; only surface limit feedback.
            if outcome == 2 {
                self.apps_pin_cap_notice.set(true);
                self.show_toast(
                    self.tr_args(
                        "appsPinLimitToast",
                        &[("max", &MAX_PINNED_RAIL_APPS.to_string())],
                    ),
                    OpsToastTone::Warning,
                );
            } else {
                self.apps_pin_cap_notice.set(false);
            }
        }
        pub fn bump_bot_form_avatar_upload_seq(self) -> u64 {
            self.bot_form_avatar_upload_seq.with(|seq| {
                *seq = seq.wrapping_add(1);
                *seq
            })
        }
        pub fn current_bot_form_avatar_upload_seq(self) -> u64 {
            self.bot_form_avatar_upload_seq.with(|seq| *seq)
        }
        /// Whether a Beacon modal is currently mounted and visible on the active surface
        /// (reactive read for `computed` back traps and iOS swipe-back guards).
        pub fn has_mounted_beacon_modal(self) -> bool {
            !self.settings_open.get()
                && !self.command_palette_open.get()
                && self.rail_view.get() == RailView::Apps
                && self.active_workspace_app.get() == Some(WorkspaceAppId::Beacon)
                && !self.is_workspace_guest()
                && self.monitor.modal.get() != crate::monitor_state::MonitorModal::None
        }
        /// Untracked equivalent of [`Self::has_mounted_beacon_modal`] for event/back handlers.
        pub fn has_mounted_beacon_modal_untracked(self) -> bool {
            !self.settings_open.get_untracked()
                && !self.command_palette_open.get_untracked()
                && self.rail_view.get_untracked() == RailView::Apps
                && self.active_workspace_app.get_untracked() == Some(WorkspaceAppId::Beacon)
                && !self.is_workspace_guest_untracked()
                && self.monitor.modal.get_untracked() != crate::monitor_state::MonitorModal::None
        }
        /// Whether a Pulse Analytics modal is currently mounted and visible on the active surface
        /// (reactive read for `computed` back traps and iOS swipe-back guards).
        pub fn has_mounted_pulse_modal(self) -> bool {
            !self.settings_open.get()
                && !self.command_palette_open.get()
                && (self.rail_view.get() == RailView::Analytics
                    || (self.rail_view.get() == RailView::Apps
                        && self.active_workspace_app.get() == Some(WorkspaceAppId::Pulse)))
                && !self.is_workspace_guest()
                && self.analytics.modal.get() != crate::analytics_state::AnalyticsModal::None
        }
        /// Untracked equivalent of [`Self::has_mounted_pulse_modal`] for event/back handlers.
        pub fn has_mounted_pulse_modal_untracked(self) -> bool {
            !self.settings_open.get_untracked()
                && !self.command_palette_open.get_untracked()
                && (self.rail_view.get_untracked() == RailView::Analytics
                    || (self.rail_view.get_untracked() == RailView::Apps
                        && self.active_workspace_app.get_untracked()
                            == Some(WorkspaceAppId::Pulse)))
                && !self.is_workspace_guest_untracked()
                && self.analytics.modal.get_untracked()
                    != crate::analytics_state::AnalyticsModal::None
        }
        /// Whether a Pulse Analytics popover or mobile bottom sheet (`site_menu_open`,
        /// `more_menu_open`, `realtime_popover_open`) is currently mounted on the active surface.
        pub fn has_mounted_pulse_popover(self) -> bool {
            !self.settings_open.get()
                && !self.command_palette_open.get()
                && (self.rail_view.get() == RailView::Analytics
                    || (self.rail_view.get() == RailView::Apps
                        && self.active_workspace_app.get() == Some(WorkspaceAppId::Pulse)))
                && !self.is_workspace_guest()
                && self.analytics.has_open_popover()
        }
        /// Untracked equivalent of [`Self::has_mounted_pulse_popover`] for event/back handlers.
        pub fn has_mounted_pulse_popover_untracked(self) -> bool {
            !self.settings_open.get_untracked()
                && !self.command_palette_open.get_untracked()
                && (self.rail_view.get_untracked() == RailView::Analytics
                    || (self.rail_view.get_untracked() == RailView::Apps
                        && self.active_workspace_app.get_untracked()
                            == Some(WorkspaceAppId::Pulse)))
                && !self.is_workspace_guest_untracked()
                && self.analytics.has_open_popover_untracked()
        }
        /// Whether an Issues modal/dialog/sheet or popover is currently mounted.
        pub fn has_mounted_issues_modal(self) -> bool {
            !self.settings_open.get()
                && !self.command_palette_open.get()
                && self.issues.has_open_modal_or_popover()
        }
        /// Untracked equivalent of [`Self::has_mounted_issues_modal`] for event/back handlers.
        pub fn has_mounted_issues_modal_untracked(self) -> bool {
            !self.settings_open.get_untracked()
                && !self.command_palette_open.get_untracked()
                && self.issues.has_open_modal_or_popover_untracked()
        }
        /// Whether the currently active workspace app owns a Desktop `P::canvas()`
        /// navigation sidebar (Scheme A: Issues takes over the canvas sidebar slot;
        /// Pulse, Beacon, and All Apps Hub run full-width with zero left sidebar).
        pub fn active_workspace_app_has_canvas_sidebar(self) -> bool {
            self.active_workspace_app
                .get()
                .is_some_and(|a| a.descriptor().has_canvas_sidebar)
        }
        /// Untracked equivalent of [`Self::active_workspace_app_has_canvas_sidebar`].
        pub fn active_workspace_app_has_canvas_sidebar_untracked(self) -> bool {
            self.active_workspace_app
                .get_untracked()
                .is_some_and(|a| a.descriptor().has_canvas_sidebar)
        }
        /// Whether Issues Triage auto-tucks the low-frequency left canvas sidebar into
        /// a slide-over drawer (`< 1080pt`, unless explicitly pinned in `960..1079pt`)
        /// so standard desktop windows (`>= 1080pt`, including `1120pt`/`1200pt`/`1280pt`/`1360pt`)
        /// preserve a persistent 3-column layout (Sidebar + Queue + Editorial Detail) while
        /// narrow split windows automatically tuck into 2-column focus mode.
        pub fn issues_triage_sidebar_uses_drawer(self) -> bool {
            let vf = self.viewport_flags_memo.get();
            if vf.sidebar_as_drawer {
                return true;
            }
            if self.issues.active_nav.get() == crate::issues_state::IssuesNavSection::Triage
                && !self.is_workspace_guest()
            {
                let w = self.viewport.get().width;
                if w < 960.0 {
                    return true;
                }
                if w < 1080.0 && !self.issues.triage_sidebar_pinned.get() {
                    return true;
                }
            }
            false
        }
        /// Untracked equivalent of [`Self::issues_triage_sidebar_uses_drawer`].
        pub fn issues_triage_sidebar_uses_drawer_untracked(self) -> bool {
            let vf = self.viewport_flags_memo.get_untracked();
            if vf.sidebar_as_drawer {
                return true;
            }
            if self.issues.active_nav.get_untracked()
                == crate::issues_state::IssuesNavSection::Triage
                && !self.is_workspace_guest_untracked()
            {
                let w = self.viewport.get_untracked().width;
                if w < 960.0 {
                    return true;
                }
                if w < 1080.0 && !self.issues.triage_sidebar_pinned.get_untracked() {
                    return true;
                }
            }
            false
        }
        /// Whether the active workspace app's canvas sidebar currently mounts as the
        /// slide-over drawer overlay (`pad-sidebar-drawer`) rather than docking inline.
        pub fn apps_sidebar_uses_drawer(self) -> bool {
            if self.viewport_flags_memo.get().sidebar_as_drawer {
                return true;
            }
            self.rail_view.get() == RailView::Apps
                && self.active_workspace_app.get() == Some(WorkspaceAppId::Issues)
                && self.issues_triage_sidebar_uses_drawer()
        }
        /// Untracked equivalent of [`Self::apps_sidebar_uses_drawer`].
        pub fn apps_sidebar_uses_drawer_untracked(self) -> bool {
            if self.viewport_flags_memo.get_untracked().sidebar_as_drawer {
                return true;
            }
            self.rail_view.get_untracked() == RailView::Apps
                && self.active_workspace_app.get_untracked() == Some(WorkspaceAppId::Issues)
                && self.issues_triage_sidebar_uses_drawer_untracked()
        }
        /// Dismisses transient Beacon/Pulse/Issues modals and popovers across non-Rail navigation
        /// and route dismissal, optionally resetting Level-4 mobile sub-routes.
        pub fn dismiss_workspace_app_transient_overlays(self, reset_mobile_node: bool) {
            batch(|| {
                if reset_mobile_node {
                    self.monitor.mobile_node_open.set(false);
                    self.issues.mobile_detail_open.set(false);
                    self.issues.mobile_channel_issues_id.set(None);
                }
                self.apps_switcher_menu_open.set(false);
                self.apps_rail_popover_open.set(false);
                self.apps_mobile_sheet_app.set(None);
                self.monitor.close_modal();
                self.monitor.dismiss_popovers();
                self.analytics.close_modal();
                self.analytics.dismiss_popovers();
                self.issues.close_modal();
                self.issues.dismiss_popovers();
                self.issues.triage_editing_title.set(false);
                self.issues.triage_editing_desc.set(false);
            });
        }
        pub fn open_apps_hub(self) {
            if !self.has_visible_workspace_apps_untracked() {
                return;
            }
            batch(|| {
                self.close_pad_sidebar_drawer();
                self.workspace_menu_open.set(false);
                self.user_menu_source.set(0);
                self.support.dismiss_all_popovers();
                self.support.mobile_chat_open.set(false);
                self.dismiss_workspace_app_transient_overlays(true);
                self.context_menu_message_id.set(None);
                self.image_context_menu_key.set(None);
                self.hover_menu_open.set(false);
                self.hovered_message_id.set(None);
                self.active_workspace_app.set(None);
                self.rail_view.set(RailView::Apps);
            });
            if !self.is_workspace_guest_untracked() {
                crate::issues_api::hydrate_issues(self, false);
                crate::analytics_api::hydrate_analytics(self, false);
                crate::monitor_api::hydrate_monitor(self, false);
            }
        }
        pub fn open_workspace_app(self, app: WorkspaceAppId) {
            if app.descriptor().restricted_from_guests && self.is_workspace_guest_untracked() {
                return;
            }
            batch(|| {
                self.close_pad_sidebar_drawer();
                self.workspace_menu_open.set(false);
                self.user_menu_source.set(0);
                self.support.dismiss_all_popovers();
                self.support.mobile_chat_open.set(false);
                self.monitor.mobile_node_open.set(false);
                self.issues.mobile_channel_issues_id.set(None);
                self.mobile_chat_open.set(false);
                self.apps_switcher_menu_open.set(false);
                self.apps_rail_popover_open.set(false);
                self.apps_mobile_sheet_app.set(None);
                if self.rail_view.get_untracked() != RailView::Apps
                    || self.active_workspace_app.get_untracked() != Some(app)
                {
                    self.dismiss_workspace_app_transient_overlays(false);
                }
                self.context_menu_message_id.set(None);
                self.image_context_menu_key.set(None);
                self.hover_menu_open.set(false);
                self.hovered_message_id.set(None);
                self.active_workspace_app.set(Some(app));
                self.rail_view.set(RailView::Apps);
                if app == WorkspaceAppId::Issues
                    && self.right_panel.get_untracked() == RightPanel::ChannelIssues
                {
                    self.set_right_panel_adaptive(RightPanel::None);
                }
            });
            match app {
                WorkspaceAppId::Issues => crate::issues_api::hydrate_issues(self, false),
                WorkspaceAppId::Pulse => crate::analytics_api::hydrate_analytics(self, false),
                WorkspaceAppId::Beacon => {
                    crate::monitor_api::hydrate_monitor(self, false);
                    crate::monitor_api::ensure_monitor_poller(self);
                }
            }
        }

        /// Opens a channel-scoped Issue detail for an external Guest without exposing the
        /// restricted global Workspace Apps hub (Triage / Projects / Pulse / Beacon).
        pub fn open_guest_channel_issue(self, channel_id: Uuid, issue_id: Uuid) {
            if channel_id.is_nil() {
                return;
            }
            let in_invited_channel = self
                .channels
                .with_untracked(|chs| chs.iter().any(|c| c.id == channel_id && !c.is_direct()));
            if !in_invited_channel {
                return;
            }
            let is_compact = self.viewport_flags_memo.get_untracked().is_compact_shell;
            crate::issues_api::hydrate_issues(self, false);
            if is_compact {
                self.select_channel(channel_id);
                batch(|| {
                    self.dismiss_workspace_app_transient_overlays(true);
                    self.right_panel.set(RightPanel::None);
                    self.active_workspace_app.set(None);
                    self.rail_view.set(RailView::Home);
                    self.mobile_chat_open.set(true);
                    self.issues.mobile_channel_issues_id.set(Some(channel_id));
                    self.issues.select_issue(issue_id, false);
                    self.issues.mobile_detail_open.set(true);
                });
            } else {
                batch(|| {
                    self.close_pad_sidebar_drawer();
                    self.workspace_menu_open.set(false);
                    self.user_menu_source.set(0);
                    self.support.dismiss_all_popovers();
                    self.support.mobile_chat_open.set(false);
                    self.monitor.mobile_node_open.set(false);
                    self.issues.mobile_channel_issues_id.set(None);
                    self.mobile_chat_open.set(false);
                    self.apps_switcher_menu_open.set(false);
                    self.apps_rail_popover_open.set(false);
                    self.apps_mobile_sheet_app.set(None);
                    self.context_menu_message_id.set(None);
                    self.image_context_menu_key.set(None);
                    self.hover_menu_open.set(false);
                    self.hovered_message_id.set(None);
                    self.issues
                        .active_nav
                        .set(crate::issues_state::IssuesNavSection::Channel(channel_id));
                    self.active_workspace_app.set(Some(WorkspaceAppId::Issues));
                    self.rail_view.set(RailView::Apps);
                    if self.right_panel.get_untracked() == RightPanel::ChannelIssues {
                        self.set_right_panel_adaptive(RightPanel::None);
                    }
                    self.issues.select_issue(issue_id, true);
                });
            }
        }

        /// Scrubs in-memory and locally cached `monitor_card` / `analytics_card` / restricted `issue_card`
        /// telemetry for `workspace_id` and clears active Beacon / Pulse / global Issues memory state
        /// when downgraded to Guest.
        pub fn scrub_restricted_cards_for_guest_downgrade(self, workspace_id: Uuid) {
            if workspace_id.is_nil() {
                return;
            }
            let is_active_ws = self.active_workspace_id.get_untracked() == workspace_id;
            if is_active_ws {
                let allowed_chs: HashSet<Uuid> = self
                    .channels
                    .with_untracked(|chs| chs.iter().map(|c| c.id).collect());
                let was_in_allowed_channel_issue = self.active_workspace_app.get_untracked()
                    == Some(WorkspaceAppId::Issues)
                    && matches!(
                        self.issues.active_nav.get_untracked(),
                        crate::issues_state::IssuesNavSection::Channel(cid)
                            if allowed_chs.contains(&cid)
                    );
                batch(|| {
                    self.monitor.clear_for_guest_downgrade();
                    self.analytics.clear_for_guest_downgrade();
                    self.issues
                        .clear_for_guest_downgrade_with_channels(Some(&allowed_chs));
                    if self.rail_view.get_untracked() == RailView::Apps
                        && !was_in_allowed_channel_issue
                    {
                        self.active_workspace_app.set(None);
                        self.apps_switcher_menu_open.set(false);
                        self.apps_rail_popover_open.set(false);
                        self.rail_view.set(RailView::Home);
                    }
                    if self.live_mode.get_untracked() {
                        self.issues.hydrated_workspace_id.set(None);
                    }
                    if self.has_any_monitor_cards_memo.get_untracked() {
                        self.monitor_cards.update(|m| {
                            for card in m.values_mut() {
                                if !card.redacted {
                                    *card =
                                        oarchat_protocol::MonitorCardDto::redacted_placeholder();
                                }
                            }
                        });
                    }
                    if self.has_any_analytics_cards_memo.get_untracked() {
                        self.analytics_cards.update(|m| {
                            for card in m.values_mut() {
                                if !card.redacted {
                                    *card =
                                        oarchat_protocol::AnalyticsCardDto::redacted_placeholder();
                                }
                            }
                        });
                    }
                    if self.has_any_issue_cards_memo.get_untracked() {
                        self.issue_cards.update(|m| {
                            for card in m.values_mut() {
                                if card.is_restricted_for_guest() && !card.redacted {
                                    *card =
                                        oarchat_protocol::IssueCardDto::redacted_placeholder();
                                }
                            }
                        });
                    }
                });
            }
            crate::local_cache::scrub_restricted_cards_for_guest_workspace(workspace_id);
        }
        pub fn step_back_workspace_app(self) -> bool {
            if self.rail_view.get_untracked() == RailView::Apps
                && let Some(app) = self.active_workspace_app.get_untracked()
            {
                if app == WorkspaceAppId::Beacon && self.monitor.mobile_node_open.get_untracked() {
                    self.dismiss_workspace_app_transient_overlays(true);
                    return true;
                }
                if app == WorkspaceAppId::Issues && self.issues.mobile_detail_open.get_untracked() {
                    self.issues.mobile_detail_open.set(false);
                    self.issues.close_modal();
                    self.issues.dismiss_popovers();
                    return true;
                }
                if app == WorkspaceAppId::Issues
                    && self.issues.mobile_project_id.get_untracked().is_some()
                {
                    self.issues.mobile_project_id.set(None);
                    self.issues.close_modal();
                    self.issues.dismiss_popovers();
                    return true;
                }
                if app == WorkspaceAppId::Issues
                    && self.issues.mobile_channel_filter.get_untracked().is_some()
                {
                    self.issues.mobile_channel_filter.set(None);
                    self.issues.close_modal();
                    self.issues.dismiss_popovers();
                    return true;
                }
                batch(|| {
                    self.dismiss_workspace_app_transient_overlays(true);
                    self.active_workspace_app.set(None);
                });
                true
            } else {
                false
            }
        }
        pub fn resolve_known_file_meta(
            self,
            file_id: Uuid,
            fallback_name: Option<&str>,
            fallback_mime: Option<&str>,
        ) -> (String, String, u64, Option<u32>, Option<u32>, Option<String>) {
            let mut name = fallback_name
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            let mut mime = fallback_mime
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            let mut size = 0u64;
            let mut width = None;
            let mut height = None;
            let mut thumbhash = None;

            self.workspace_files.with_untracked(|files| {
                if let Some(f) = files.iter().find(|f| f.id == file_id) {
                    if name.is_none() && !f.name.trim().is_empty() {
                        name = Some(f.name.clone());
                    }
                    if mime.is_none() && !f.mime.trim().is_empty() {
                        mime = Some(f.mime.clone());
                    }
                    if size == 0 {
                        size = f.size_bytes;
                    }
                }
            });

            let mut scan_msgs = |list: &Vec<ChatMessageItem>| {
                for m in list {
                    if let Some(a) = m.attachments.iter().find(|a| a.id == file_id) {
                        if name.is_none() && !a.name.trim().is_empty() {
                            name = Some(a.name.clone());
                        }
                        if mime.is_none() && !a.mime.trim().is_empty() {
                            mime = Some(a.mime.clone());
                        }
                        if size == 0 {
                            size = a.size_bytes;
                        }
                        if width.is_none() {
                            width = a.width;
                        }
                        if height.is_none() {
                            height = a.height;
                        }
                        if thumbhash.is_none() {
                            thumbhash = a.thumbhash.clone();
                        }
                        return true;
                    }
                }
                false
            };
            let _ = self.messages.with_untracked(&mut scan_msgs)
                || self.mentions_list.with_untracked(&mut scan_msgs)
                || self.saved_items.with_untracked(&mut scan_msgs)
                || self.later_items.with_untracked(&mut scan_msgs)
                || self.pinned_items.with_untracked(&mut scan_msgs)
                || self.threads_list.with_untracked(&mut scan_msgs);

            self.overlay.with_untracked(|ov| match ov {
                Some(ActiveOverlay::ImageLightbox {
                    file_id: fid,
                    title,
                    size_bytes,
                    width: w,
                    height: h,
                    gallery,
                    ..
                }) => {
                    if let Some(a) = gallery.iter().find(|a| a.id == file_id) {
                        if name.is_none() && !a.name.trim().is_empty() {
                            name = Some(a.name.clone());
                        }
                        if mime.is_none() && !a.mime.trim().is_empty() {
                            mime = Some(a.mime.clone());
                        }
                        if size == 0 {
                            size = a.size_bytes;
                        }
                        if width.is_none() {
                            width = a.width;
                        }
                        if height.is_none() {
                            height = a.height;
                        }
                        if thumbhash.is_none() {
                            thumbhash = a.thumbhash.clone();
                        }
                    } else if *fid == Some(file_id) {
                        if name.is_none() && !title.trim().is_empty() {
                            name = Some(title.clone());
                        }
                        if size == 0 {
                            size = *size_bytes;
                        }
                        if width.is_none() {
                            width = *w;
                        }
                        if height.is_none() {
                            height = *h;
                        }
                    }
                }
                Some(ActiveOverlay::FilePreview {
                    file_id: Some(fid),
                    name: n,
                    mime: m,
                    size_bytes,
                    ..
                }) if *fid == file_id => {
                    if name.is_none() && !n.trim().is_empty() {
                        name = Some(n.clone());
                    }
                    if mime.is_none() && !m.trim().is_empty() {
                        mime = Some(m.clone());
                    }
                    if size == 0 {
                        size = *size_bytes;
                    }
                }
                Some(ActiveOverlay::VideoPlayer {
                    file_id: Some(fid),
                    title,
                    size_bytes,
                    ..
                }) if *fid == file_id => {
                    if name.is_none() && !title.trim().is_empty() {
                        name = Some(title.clone());
                    }
                    if size == 0 {
                        size = *size_bytes;
                    }
                }
                Some(
                    ActiveOverlay::ForwardAttachment {
                        file_id: fid,
                        name: n,
                        mime: m,
                        size_bytes,
                        width: w,
                        height: h,
                        thumbhash: th,
                    }
                    | ActiveOverlay::WebShareReady {
                        file_id: fid,
                        name: n,
                        mime: m,
                        size_bytes,
                        width: w,
                        height: h,
                        thumbhash: th,
                    },
                ) if *fid == file_id => {
                    if name.is_none() && !n.trim().is_empty() {
                        name = Some(n.clone());
                    }
                    if mime.is_none() && !m.trim().is_empty() {
                        mime = Some(m.clone());
                    }
                    if size == 0 {
                        size = *size_bytes;
                    }
                    if width.is_none() {
                        width = *w;
                    }
                    if height.is_none() {
                        height = *h;
                    }
                    if thumbhash.is_none() {
                        thumbhash = th.clone();
                    }
                }
                _ => {}
            });

            (
                name.unwrap_or_else(|| format!("oarchat-{file_id}")),
                mime.unwrap_or_else(|| "application/octet-stream".to_string()),
                size,
                width,
                height,
                thumbhash,
            )
        }

        /// Resolves the message origin for an open media/file preview. Prefers the
        /// exact `PreviewOrigin` (channel, message, and optional thread `parent_id`)
        /// that opened the preview so jumping to the original message never lands on a
        /// forwarded copy and still opens uncached thread replies properly.
        pub fn resolve_file_origin(
            self,
            file_id: Option<Uuid>,
            explicit_origin: Option<PreviewOrigin>,
        ) -> Option<FileOriginInfo> {
            if let Some(orig) = explicit_origin {
                let (cid, mid) = (orig.channel_id, orig.message_id);
                let mut found: Option<FileOriginInfo> = None;
                let mut visit = |list: &Vec<ChatMessageItem>| {
                    if let Some(m) = list
                        .iter()
                        .find(|m| (m.id == mid || m.client_key == Some(mid)) && m.channel_id == cid)
                    {
                        found = Some(FileOriginInfo {
                            channel_id: m.channel_id,
                            message_id: m.id,
                            parent_id: m.parent_id.or(orig.parent_id),
                            sender_name: m.sender_name.clone(),
                            channel_name: String::new(),
                            created_at: m.created_at,
                        });
                        return true;
                    }
                    false
                };
                let _ = self.messages.with_untracked(&mut visit)
                    || self.mentions_list.with_untracked(&mut visit)
                    || self.saved_items.with_untracked(&mut visit)
                    || self.later_items.with_untracked(&mut visit)
                    || self.pinned_items.with_untracked(&mut visit)
                    || self.threads_list.with_untracked(&mut visit);
                let ch_name = self.channels.with_untracked(|chs| {
                    chs.iter()
                        .find(|c| c.id == cid)
                        .map(|c| {
                            if c.kind == "dm" {
                                c.name.clone()
                            } else {
                                format!("# {}", c.name)
                            }
                        })
                        .unwrap_or_default()
                });
                let mut info = found.unwrap_or(FileOriginInfo {
                    channel_id: cid,
                    message_id: mid,
                    parent_id: orig.parent_id,
                    sender_name: String::new(),
                    channel_name: String::new(),
                    created_at: Utc::now(),
                });
                info.channel_name = ch_name;
                return Some(info);
            }
            file_id.and_then(|id| self.find_file_origin(id))
        }

        pub fn find_file_origin(self, file_id: Uuid) -> Option<FileOriginInfo> {
            let mut found: Option<FileOriginInfo> = None;
            let mut visit = |list: &Vec<ChatMessageItem>| {
                for m in list {
                    if m.attachments.iter().any(|a| a.id == file_id) {
                        found = Some(FileOriginInfo {
                            channel_id: m.channel_id,
                            message_id: m.id,
                            parent_id: m.parent_id,
                            sender_name: m.sender_name.clone(),
                            channel_name: String::new(),
                            created_at: m.created_at,
                        });
                        return true;
                    }
                }
                false
            };
            let _ = self.messages.with_untracked(&mut visit)
                || self.mentions_list.with_untracked(&mut visit)
                || self.saved_items.with_untracked(&mut visit)
                || self.later_items.with_untracked(&mut visit)
                || self.pinned_items.with_untracked(&mut visit)
                || self.threads_list.with_untracked(&mut visit);

            if let Some(mut info) = found {
                info.channel_name = self.channels.with_untracked(|chs| {
                    chs.iter()
                        .find(|c| c.id == info.channel_id)
                        .map(|c| {
                            if c.kind == "dm" {
                                c.name.clone()
                            } else {
                                format!("# {}", c.name)
                            }
                        })
                        .unwrap_or_default()
                });
                return Some(info);
            }
            self.workspace_files.with_untracked(|files| {
                files.iter().find(|f| f.id == file_id).and_then(|f| {
                    let channel_id = f.channel_id?;
                    let message_id = f.message_id?;
                    let channel_name = if f.channel_kind.as_deref() == Some("dm") {
                        f.channel_name.clone()
                    } else if !f.channel_name.is_empty() {
                        format!("# {}", f.channel_name)
                    } else {
                        String::new()
                    };
                    Some(FileOriginInfo {
                        channel_id,
                        message_id,
                        parent_id: f.parent_id,
                        sender_name: f.uploader.clone(),
                        channel_name,
                        created_at: f.created_at,
                    })
                })
            })
        }

        pub fn open_file_in_channel(self, file: &WorkspaceFileItem) {
            batch(|| {
                self.overlay.set(None);
                self.notebook.panel_editing.set(false);
                self.right_panel.set(RightPanel::None);
                self.pad_sidebar_drawer_open.set(false);
                self.rail_view.set(RailView::Home);
                if let (Some(cid), Some(mid)) = (file.channel_id, file.message_id) {
                    if let Some(pid) = file.parent_id {
                        // Scroll main stream to top-level root `pid` rather than reply `mid`
                        // (which is never a top-level item and would trigger unbounded history
                        // paging when uncached), open the thread once, and highlight reply `mid`.
                        self.jump_to_message(cid, pid);
                        if self.active_thread_root_id.get_untracked() != Some(pid)
                            || self.right_panel.get_untracked() != RightPanel::Thread
                        {
                            self.open_thread(pid);
                        }
                        self.thread_scroll_to_message_request.set(Some(mid));
                        self.trigger_message_highlight(mid);
                    } else {
                        self.jump_to_message(cid, mid);
                    }
                    return;
                }
                if let Some(cid) = file.channel_id {
                    self.select_channel(cid);
                    self.mobile_chat_open.set(true);
                }
            });
        }
        pub fn remove_workspace_file_local(self, file_id: Uuid) {
            batch(|| {
                retain_vec_if(self.workspace_files, |f| f.id != file_id);
                self.files_deleting_ids.update(|s| {
                    s.remove(&file_id);
                });
                self.files_downloading_ids.update(|s| {
                    s.remove(&file_id);
                });
                let close_ov = self.overlay.with_untracked(|ov| match ov {
                    Some(
                        ActiveOverlay::FileActionSheet(fid)
                        | ActiveOverlay::ConfirmDeleteFile { file_id: fid, .. }
                        | ActiveOverlay::ForwardAttachment { file_id: fid, .. }
                        | ActiveOverlay::WebShareReady { file_id: fid, .. },
                    ) => *fid == file_id,
                    Some(
                        ActiveOverlay::FilePreview { file_id: Some(fid), .. }
                        | ActiveOverlay::ImageLightbox { file_id: Some(fid), .. }
                        | ActiveOverlay::VideoPlayer { file_id: Some(fid), .. },
                    ) => *fid == file_id,
                    _ => false,
                });
                if close_ov {
                    self.overlay.set(None);
                    if self.file_preview_content.with_untracked(|c| c.as_ref().is_some_and(|(id, _)| *id == file_id)) {
                        self.file_preview_content.set(None);
                    }
                    if self.file_preview_parsed.with_untracked(|c| c.as_ref().is_some_and(|(id, _)| *id == file_id)) {
                        self.file_preview_parsed.set(None);
                    }
                    if self.file_preview_error.with_untracked(|c| c.as_ref().is_some_and(|(id, _)| *id == file_id)) {
                        self.file_preview_error.set(None);
                    }
                    if self.file_preview_loading_id.with_untracked(|c| *c == Some(file_id)) {
                        self.file_preview_loading_id.set(None);
                    }
                }
            });
            self.resolved_file_urls.retain_with(
                |(fid, _), _| *fid != file_id,
                |u| revoke_blob_url_if_needed(u.as_str()),
            );
            self.resolved_avatar_urls.retain_with(
                |fid, _| *fid != file_id,
                |u| revoke_blob_url_if_needed(u.as_str()),
            );
            self.direct_url_expiries
                .with(|m| m.retain(|(fid, _), _| *fid != file_id));
            self.thumbhash_srcs.retain_with(|fid, _| *fid != file_id, |_| {});
            self.resolved_media_dimensions.retain_with(|fid, _| *fid != file_id, |_| {});
            self.video_poster_settled.retain_with(|fid, _| *fid != file_id, |_| {});
            crate::live_api_ext::evict_cached_media_for_file_ids(vec![file_id]);
        }
    }

    pub fn draft_mentions_to_dtos(mentions: &[DraftMention]) -> Vec<DraftMentionDto> {
        mentions.iter().map(|m| DraftMentionDto { start: m.start, end: Utf16Offset(m.start.0.saturating_add(m.length.0)), user_id: m.user_id.to_string(), display_name: m.display_name.clone() }).collect()
    }
    pub fn draft_mentions_from_dtos(dtos: &[DraftMentionDto]) -> Vec<DraftMention> {
        dtos.iter().filter_map(|d| Some(DraftMention { user_id: Uuid::parse_str(d.user_id.trim()).ok()?, display_name: d.display_name.clone(), start: d.start, length: Utf16Offset(d.end.0.saturating_sub(d.start.0)) })).collect()
    }
    pub fn validate_draft_mentions(text: &str, mentions: &[DraftMention]) -> Vec<Uuid> {
        let utf16: Vec<u16> = text.encode_utf16().collect();
        let mut out = Vec::new();
        for m in mentions {
            let (start, end) = (m.start.0 as usize, (m.start.0 as usize).saturating_add(m.length.0 as usize));
            let variants = crate::composer::mention_token_variants(&m.display_name);
            if start < end
                && end <= utf16.len()
                && String::from_utf16(&utf16[start..end]).is_ok_and(|s| {
                    let trimmed = s.trim_end();
                    variants.iter().any(|tok| s == *tok || trimmed == *tok)
                })
                && crate::composer::is_valid_mention_at(text, start, &m.display_name)
                && !out.contains(&m.user_id)
            {
                out.push(m.user_id);
            }
        }
        out
    }
    fn load_persisted_collapsed_categories() -> HashSet<Uuid> {
        nsh_core::storage::Storage::get_item("oarchat.pref.collapsed_categories").and_then(|raw| serde_json::from_str::<Vec<Uuid>>(&raw).ok()).map(|v| v.into_iter().collect()).unwrap_or_default()
    }
    pub fn persist_collapsed_categories(ids: &HashSet<Uuid>) {
        let list: Vec<Uuid> = ids.iter().copied().collect();
        if let Ok(json) = serde_json::to_string(&list) { let _ = nsh_core::storage::Storage::set_item("oarchat.pref.collapsed_categories", &json); }
    }
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum CustomShortcutSlot {
        QuickSwitcher,
        ToggleSidebar,
        OpenSettings,
        NewChannel,
    }
    impl CustomShortcutSlot {
        pub const fn default_binding(self) -> &'static str {
            match self {
                Self::QuickSwitcher => "mod+k",
                Self::ToggleSidebar => "mod+\\",
                Self::OpenSettings => "mod+,",
                Self::NewChannel => "mod+n",
            }
        }
    }
    #[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
    pub struct CustomShortcuts {
        pub quick_switcher: String,
        pub toggle_sidebar: String,
        pub open_settings: String,
        pub new_channel: String,
    }
    impl Default for CustomShortcuts {
        fn default() -> Self {
            Self {
                quick_switcher: CustomShortcutSlot::QuickSwitcher.default_binding().to_string(),
                toggle_sidebar: CustomShortcutSlot::ToggleSidebar.default_binding().to_string(),
                open_settings: CustomShortcutSlot::OpenSettings.default_binding().to_string(),
                new_channel: CustomShortcutSlot::NewChannel.default_binding().to_string(),
            }
        }
    }
    impl CustomShortcuts {
        pub fn get(&self, slot: CustomShortcutSlot) -> &str {
            match slot {
                CustomShortcutSlot::QuickSwitcher => &self.quick_switcher,
                CustomShortcutSlot::ToggleSidebar => &self.toggle_sidebar,
                CustomShortcutSlot::OpenSettings => &self.open_settings,
                CustomShortcutSlot::NewChannel => &self.new_channel,
            }
        }
        pub fn set(&mut self, slot: CustomShortcutSlot, value: String) {
            match slot {
                CustomShortcutSlot::QuickSwitcher => self.quick_switcher = value,
                CustomShortcutSlot::ToggleSidebar => self.toggle_sidebar = value,
                CustomShortcutSlot::OpenSettings => self.open_settings = value,
                CustomShortcutSlot::NewChannel => self.new_channel = value,
            }
        }
        pub fn is_customized(&self) -> bool {
            let apple = nsh_core::prelude::try_apple_keys().unwrap_or(cfg!(target_os = "macos"));
            [
                CustomShortcutSlot::QuickSwitcher,
                CustomShortcutSlot::ToggleSidebar,
                CustomShortcutSlot::OpenSettings,
                CustomShortcutSlot::NewChannel,
            ]
            .into_iter()
            .any(|slot| !Self::same_keystroke(self.get(slot), slot.default_binding(), apple))
        }
        /// Returns whether two shortcut strings parse to the same `Keystroke` on `apple`.
        pub fn same_keystroke(a: &str, b: &str, apple: bool) -> bool {
            let pa = nsh_core::keymap::Keystroke::parse_with(a.trim(), apple).ok();
            let pb = nsh_core::keymap::Keystroke::parse_with(b.trim(), apple).ok();
            pa.is_some() && pa == pb
        }
        /// Returns whether `raw` parses as a valid, non-OS-reserved global shortcut on `(os, apple)`.
        /// Requires a shortcut modifier (`Cmd` / `Ctrl` / `Alt`) or a function key (`F1`-`F24`) so
        /// bare typing keys can never hijack text input or navigation, rejects standard text-editing
        /// keystrokes (`edits_text()`), ensures `desktop::Shortcut::parse` accepts the binding (so
        /// native menu items never panic), and rejects collisions with fixed built-in app shortcuts.
        pub fn is_valid_binding(raw: &str, os: nsh_core::platform::Os, apple: bool) -> bool {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                return false;
            }
            let Ok(ks) = nsh_core::keymap::Keystroke::parse_with(trimmed, apple) else {
                return false;
            };
            if nsh_core::desktop::Shortcut::parse(trimmed, apple).is_err()
                || nsh_core::desktop::Shortcut::parse(trimmed, cfg!(target_os = "macos")).is_err()
            {
                return false;
            }
            if ks.reserved(os).is_some() || ks.edits_text() {
                return false;
            }
            if !ks.modifiers.holds_shortcut() && !matches!(ks.key, nsh_core::keymap::Key::F(_)) {
                return false;
            }
            const FIXED_APP_BINDINGS: &[&str] = &[
                "cmd+u",
                "ctrl+u",
                "mod+w",
                "mod+b",
                "mod+i",
                "mod+e",
                "mod+shift+u",
                "mod+shift+z",
                "mod+1",
                "mod+2",
                "mod+3",
                "mod+4",
                "mod+5",
                "mod+6",
                "mod+7",
                "mod+8",
                "mod+shift+l",
                "mod+shift+d",
                "mod+shift+n",
            ];
            !FIXED_APP_BINDINGS.iter().any(|fixed| {
                nsh_core::keymap::Keystroke::parse_with(fixed, apple).ok() == Some(ks)
            })
        }
        /// Returns the validated binding for `slot` (falling back to the slot's default if invalid/reserved),
        /// suitable for native desktop menu item `.shortcut(...)` display & interception.
        pub fn effective_binding(
            &self,
            slot: CustomShortcutSlot,
            os: nsh_core::platform::Os,
            apple: bool,
        ) -> String {
            let raw = self.get(slot).trim();
            if Self::is_valid_binding(raw, os, apple) {
                raw.to_string()
            } else {
                slot.default_binding().to_string()
            }
        }
    }
    fn load_persisted_screen_capture_protection() -> bool {
        nsh_core::storage::Storage::get_item("oarchat.pref.screen_capture_protection.v1")
            .is_some_and(|v| v == "1" || v.eq_ignore_ascii_case("true"))
    }
    fn persist_screen_capture_protection(enabled: bool) {
        let _ = nsh_core::storage::Storage::set_item(
            "oarchat.pref.screen_capture_protection.v1",
            if enabled { "1" } else { "0" },
        );
    }
    fn load_persisted_custom_shortcuts() -> CustomShortcuts {
        nsh_core::storage::Storage::get_item("oarchat.pref.custom_shortcuts.v1")
            .and_then(|raw| serde_json::from_str::<CustomShortcuts>(&raw).ok())
            .unwrap_or_default()
    }
    fn persist_custom_shortcuts(sc: &CustomShortcuts) {
        if let Ok(json) = serde_json::to_string(sc) {
            let _ = nsh_core::storage::Storage::set_item("oarchat.pref.custom_shortcuts.v1", &json);
        }
    }
    const EMOJI_MEMORY_KEY_PREFIX: &str = "oarchat.pref.emoji_memory.";
    const EMOJI_MEMORY_LOCAL_KEY: &str = "oarchat.pref.emoji_memory.local";
    const MAX_TRACKED_EMOJI_RECORDS: usize = 32;
    const MAX_RECENT_EMOJIS: usize = 16;

    fn emoji_memory_storage_key(user_id: Option<Uuid>) -> Option<String> {
        match user_id {
            Some(uid) if !uid.is_nil() => Some(format!("{EMOJI_MEMORY_KEY_PREFIX}{uid}")),
            _ if !cfg!(test) => Some(EMOJI_MEMORY_LOCAL_KEY.to_string()),
            _ => None,
        }
    }

    fn canonical_memory_emoji(raw: &str) -> String {
        let stripped = oarchat_i18n::emoji_catalog::strip_skin_tone_modifiers(raw);
        let candidate = if stripped.is_empty() {
            raw.trim()
        } else {
            stripped.as_str()
        };
        if candidate.is_empty() {
            return String::new();
        }
        oarchat_i18n::emoji_catalog::emoji_catalog()
            .lookup(candidate)
            .map_or_else(|| candidate.to_string(), |e| e.glyph.clone())
    }

    fn emoji_frecency_score(record: &EmojiMemoryRecord, now_ms: i64) -> f64 {
        let age_days = ((now_ms - record.last_used_ms).max(0) as f64) / 86_400_000.0;
        ((record.count as f64) + 1.0).ln() / (1.0 + age_days / 7.0)
    }

    fn rank_recent_emojis(records: &[EmojiMemoryRecord], now_ms: i64) -> Vec<String> {
        let mut out: Vec<String> = Vec::with_capacity(MAX_RECENT_EMOJIS);
        if !records.is_empty() {
            if let Some(latest) = records.iter().max_by_key(|r| (r.last_used_ms, r.count)) {
                out.push(latest.emoji.clone());
            }
            let mut rest: Vec<&EmojiMemoryRecord> = records
                .iter()
                .filter(|r| out.first().is_none_or(|top| top != &r.emoji))
                .collect();
            rest.sort_by(|a, b| {
                emoji_frecency_score(b, now_ms)
                    .total_cmp(&emoji_frecency_score(a, now_ms))
                    .then_with(|| b.last_used_ms.cmp(&a.last_used_ms))
                    .then_with(|| b.count.cmp(&a.count))
            });
            for r in rest {
                if out.len() >= MAX_RECENT_EMOJIS {
                    break;
                }
                if !out.contains(&r.emoji) {
                    out.push(r.emoji.clone());
                }
            }
        }
        for def in default_recent_emojis() {
            if out.len() >= MAX_RECENT_EMOJIS {
                break;
            }
            if !out.contains(&def) {
                out.push(def);
            }
        }
        out
    }

    fn normalize_persisted_emoji_memory(mut mem: PersistedEmojiMemory) -> PersistedEmojiMemory {
        let mut deduped: Vec<EmojiMemoryRecord> =
            Vec::with_capacity(mem.items.len().min(MAX_TRACKED_EMOJI_RECORDS));
        for mut rec in mem.items {
            rec.emoji = canonical_memory_emoji(&rec.emoji);
            if rec.emoji.is_empty() || rec.count == 0 {
                continue;
            }
            rec.count = rec.count.min(10_000);
            if let Some(ex) = deduped.iter_mut().find(|x| x.emoji == rec.emoji) {
                ex.count = ex.count.max(rec.count).min(10_000);
                ex.last_used_ms = ex.last_used_ms.max(rec.last_used_ms);
            } else {
                deduped.push(rec);
            }
        }
        deduped.truncate(MAX_TRACKED_EMOJI_RECORDS);
        mem.items = deduped;
        if !oarchat_i18n::emoji_catalog::SKIN_TONES.contains(&mem.skin_tone.as_str()) {
            mem.skin_tone.clear();
        }
        mem.v = mem.v.max(1);
        mem
    }

    fn parse_persisted_emoji_memory_value(val: &serde_json::Value) -> Option<PersistedEmojiMemory> {
        let mem: PersistedEmojiMemory = serde_json::from_value(val.clone()).ok()?;
        Some(normalize_persisted_emoji_memory(mem))
    }

    fn merge_emoji_memory_records(
        local: &[EmojiMemoryRecord],
        remote: &[EmojiMemoryRecord],
        now_ms: i64,
    ) -> Vec<EmojiMemoryRecord> {
        let mut merged: Vec<EmojiMemoryRecord> =
            Vec::with_capacity((local.len() + remote.len()).min(MAX_TRACKED_EMOJI_RECORDS));
        for rec in local.iter().chain(remote.iter()) {
            let emoji = canonical_memory_emoji(&rec.emoji);
            if emoji.is_empty() || rec.count == 0 {
                continue;
            }
            let count = rec.count.min(10_000);
            if let Some(ex) = merged.iter_mut().find(|x| x.emoji == emoji) {
                ex.count = ex.count.max(count).min(10_000);
                ex.last_used_ms = ex.last_used_ms.max(rec.last_used_ms);
            } else {
                merged.push(EmojiMemoryRecord {
                    emoji,
                    count,
                    last_used_ms: rec.last_used_ms,
                });
            }
        }
        if merged.len() > MAX_TRACKED_EMOJI_RECORDS {
            merged.sort_by(|a, b| {
                emoji_frecency_score(b, now_ms)
                    .total_cmp(&emoji_frecency_score(a, now_ms))
                    .then_with(|| b.last_used_ms.cmp(&a.last_used_ms))
            });
            merged.truncate(MAX_TRACKED_EMOJI_RECORDS);
        }
        merged
    }

    fn load_persisted_emoji_memory(user_id: Option<Uuid>) -> Option<PersistedEmojiMemory> {
        let key = emoji_memory_storage_key(user_id)?;
        let raw = nsh_core::storage::Storage::get_item(&key)?;
        let mem: PersistedEmojiMemory = serde_json::from_str(&raw).ok()?;
        Some(normalize_persisted_emoji_memory(mem))
    }

    fn default_recent_emojis() -> Vec<String> {
        ["👍", "❤️", "👀", "😂", "🎉", "🚀", "✅", "🔥", "🙌", "🫡", "✨", "🙏", "👏", "💯", "😊", "🤔"]
            .into_iter()
            .map(str::to_string)
            .collect()
    }
    impl LocalePreference {
        pub const fn storage_tag(self) -> &'static str {
            match self {
                Self::System => "system",
                Self::ZhCn => "zh-CN",
                Self::En => "en",
            }
        }
        pub const fn sync_mode_tag(self) -> &'static str {
            match self {
                Self::System => "system",
                Self::ZhCn | Self::En => "manual",
            }
        }
        pub fn from_storage_tag(tag: &str) -> Self {
            let trimmed = tag.trim();
            if trimmed.is_empty()
                || trimmed.eq_ignore_ascii_case("system")
                || trimmed.eq_ignore_ascii_case("auto")
            {
                Self::System
            } else {
                Self::from(Locale::from_tag(trimmed))
            }
        }
    }

    impl From<Locale> for LocalePreference {
        fn from(loc: Locale) -> Self {
            [Self::ZhCn, Self::En][(loc as usize) & 1]
        }
    }

    fn is_uninformative_posix_locale(tag: &str) -> bool {
        let base = tag
            .trim()
            .split(['.', '@'])
            .next()
            .unwrap_or("")
            .trim();
        base.is_empty()
            || base.eq_ignore_ascii_case("c")
            || base.eq_ignore_ascii_case("posix")
    }

    pub(crate) fn resolve_system_locale_from_parts<'a>(
        os_languages: impl IntoIterator<Item = &'a str>,
        os_locale: &str,
        env_vars: &[Option<&str>],
    ) -> Locale {
        let mut informative_os_tags: Vec<&str> = Vec::with_capacity(9);
        for tag in os_languages {
            if !is_uninformative_posix_locale(tag) {
                informative_os_tags.push(tag);
            }
        }
        if !is_uninformative_posix_locale(os_locale) {
            informative_os_tags.push(os_locale);
        }
        if !informative_os_tags.is_empty() {
            return Locale::resolve_preferred(informative_os_tags);
        }
        for val in env_vars.iter().flatten() {
            if !is_uninformative_posix_locale(val) {
                return Locale::from_tag(val);
            }
        }
        Locale::En
    }

    /// Reads the reactive OS preferred language list (macOS/iOS/Android/Windows/Linux/Web),
    /// prioritizing native UI language over POSIX env vars and skipping `C`/`POSIX`.
    /// Non-Chinese languages fall back cleanly to [`Locale::En`].
    pub fn detect_system_locale() -> Locale {
        let settings = nsh_core::prelude::locale_settings();
        let os_loc = nsh_core::prelude::locale();
        #[cfg(not(target_arch = "wasm32"))]
        let env_owned: [Option<String>; 3] = [
            std::env::var("LC_ALL").ok(),
            std::env::var("LC_MESSAGES").ok(),
            std::env::var("LANG").ok(),
        ];
        #[cfg(not(target_arch = "wasm32"))]
        let env_refs: [Option<&str>; 3] = [
            env_owned[0].as_deref(),
            env_owned[1].as_deref(),
            env_owned[2].as_deref(),
        ];
        #[cfg(target_arch = "wasm32")]
        let env_refs: [Option<&str>; 0] = [];
        resolve_system_locale_from_parts(
            settings.languages.as_slice().iter().map(|l| l.as_str()),
            os_loc.as_str(),
            &env_refs,
        )
    }

    pub fn detect_initial_locale_preference() -> LocalePreference {
        nsh_core::storage::Storage::get_item("oarchat.pref.locale")
            .as_deref()
            .map(LocalePreference::from_storage_tag)
            .unwrap_or(LocalePreference::System)
    }

    pub fn resolve_locale_preference(pref: LocalePreference) -> Locale {
        match pref {
            LocalePreference::System => detect_system_locale(),
            LocalePreference::ZhCn => Locale::ZhCn,
            LocalePreference::En => Locale::En,
        }
    }

    /// Reactively tracks OS language changes while the user's preference is
    /// [`LocalePreference::System`], updating UI strings and cached date/audit
    /// labels immediately without overwriting the `"system"` preference.
    pub fn wire_system_locale_sync(store: ClientStore) {
        effect(move || {
            let resolved = detect_system_locale();
            if store.locale_preference.get() == LocalePreference::System {
                store.apply_resolved_system_locale(resolved);
            }
        });
    }

    pub(crate) const BOOT_SNAPSHOT_KEY: &str = "oarchat.boot.v1";
    pub(crate) const BOOT_SIGNED_OUT_KEY: &str = "oarchat.boot.signed_out";
    const WS_SIDEBAR_INDEX_KEY: &str = "oarchat.ws_snap.index";
    const WS_SIDEBAR_PREFIX: &str = "oarchat.ws_snap.";
    const WS_NOTIFY_INDEX_KEY: &str = "oarchat.ws_notify.index";
    const WS_NOTIFY_PREFIX: &str = "oarchat.ws_notify.";
    const MAX_STORED_WS_SIDEBAR_SNAPS: usize = 12;
    const MAX_STORED_WS_NOTIFY_SNAPS: usize = 24;

    #[derive(Debug, Clone, Serialize, Deserialize)]
    struct WorkspaceNotifySnapshot {
        #[serde(default)]
        api_base_url: String,
        user_id: Uuid,
        workspace_id: Uuid,
        #[serde(default)]
        notify_levels: HashMap<Uuid, String>,
    }

    #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
    pub(crate) struct BootWorkspaceSnap {
        pub id: Uuid,
        pub name: String,
        pub slug: String,
        #[serde(default)]
        pub role: String,
        #[serde(default)]
        pub member_count: u32,
    }

    #[derive(Debug, Clone, Serialize, Deserialize)]
    pub(crate) struct BootSnapshot {
        #[serde(default)]
        pub api_base_url: String,
        pub user_id: Uuid,
        #[serde(default)]
        pub user_name: String,
        #[serde(default)]
        pub user_email: String,
        #[serde(default)]
        pub user_title: String,
        #[serde(default)]
        pub user_avatar_url: Option<String>,
        #[serde(default)]
        pub avatar_preset: Option<String>,
        #[serde(default)]
        pub status_emoji: String,
        #[serde(default)]
        pub status_text: String,
        #[serde(default)]
        pub status_expires_at: Option<DateTime<Utc>>,
        pub active_workspace_id: Uuid,
        #[serde(default)]
        pub active_channel_ids: HashMap<Uuid, Uuid>,
        #[serde(default)]
        pub workspaces: Vec<BootWorkspaceSnap>,
    }

    #[derive(Debug, Clone, Serialize, Deserialize)]
    pub(crate) struct WorkspaceSidebarSnapshot {
        #[serde(default)]
        pub api_base_url: String,
        pub user_id: Uuid,
        pub workspace_id: Uuid,
        #[serde(default)]
        pub channels: Vec<ChannelDto>,
        #[serde(default)]
        pub categories: Vec<ChannelCategoryDto>,
        #[serde(default)]
        pub notify_levels: HashMap<Uuid, String>,
    }

    /// Canonicalizes an API base URL for server-isolation comparisons:
    /// trims whitespace and trailing `/`, lowercases ONLY the case-insensitive
    /// scheme and host components, and preserves exact case of any path prefix
    /// (e.g. `HTTPS://Chat.Example.COM:8443/Team/` -> `https://chat.example.com:8443/Team`).
    pub(crate) fn normalize_api_origin(raw: &str) -> String {
        let trimmed = raw.trim().trim_end_matches('/');
        if trimmed.is_empty() {
            return String::new();
        }
        let Some((scheme, rest)) = trimmed.split_once("://") else {
            return trimmed.to_string();
        };
        let scheme_lower = scheme.to_ascii_lowercase();
        let (authority, path_and_more) = match rest.find(['/', '?', '#']) {
            Some(idx) => (&rest[..idx], &rest[idx..]),
            None => (rest, ""),
        };
        let norm_authority = if let Some((userinfo, hostport)) = authority.rsplit_once('@') {
            format!("{userinfo}@{}", hostport.to_ascii_lowercase())
        } else {
            authority.to_ascii_lowercase()
        };
        let norm_path = path_and_more.trim_end_matches('/');
        format!("{scheme_lower}://{norm_authority}{norm_path}")
    }

    pub(crate) fn detect_initial_theme() -> ThemePreference {
        match nsh_core::storage::Storage::get_item("oarchat.pref.theme").as_deref() {
            Some("light") => ThemePreference::Light,
            Some("dark") => ThemePreference::Dark,
            _ => ThemePreference::System,
        }
    }
    pub(crate) fn persist_theme_preference(pref: ThemePreference) {
        let tag = match pref {
            ThemePreference::Light => "light",
            ThemePreference::Dark => "dark",
            ThemePreference::System => "system",
        };
        let _ = nsh_core::storage::Storage::set_item("oarchat.pref.theme", tag);
    }
    pub(crate) fn detect_initial_density() -> MessageDensity {
        match nsh_core::storage::Storage::get_item("oarchat.pref.density").as_deref() {
            Some("compact") => MessageDensity::Compact,
            _ => MessageDensity::Cozy,
        }
    }
    pub(crate) fn persist_message_density(density: MessageDensity) {
        let tag = match density {
            MessageDensity::Compact => "compact",
            MessageDensity::Cozy => "cozy",
        };
        let _ = nsh_core::storage::Storage::set_item("oarchat.pref.density", tag);
    }
    pub(crate) fn detect_initial_text_scale() -> f32 {
        nsh_core::storage::Storage::get_item("oarchat.pref.text_scale")
            .and_then(|raw| raw.trim().parse::<f32>().ok())
            .filter(|v| v.is_finite() && (0.9..=1.3).contains(v))
            .unwrap_or(1.0)
    }
    pub(crate) fn persist_text_scale(scale: f32) {
        let _ = nsh_core::storage::Storage::set_item(
            "oarchat.pref.text_scale",
            format!("{:.2}", scale.clamp(0.9, 1.3)),
        );
    }
    pub(crate) fn is_boot_signed_out() -> bool {
        nsh_core::storage::Storage::get_item(BOOT_SIGNED_OUT_KEY).as_deref() == Some("1")
    }
    pub(crate) fn mark_boot_signed_out() {
        let _ = nsh_core::storage::Storage::set_item(BOOT_SIGNED_OUT_KEY, "1");
    }
    pub(crate) fn clear_boot_signed_out() {
        nsh_core::storage::Storage::remove_item(BOOT_SIGNED_OUT_KEY);
    }
    pub(crate) fn load_boot_snapshot() -> Option<BootSnapshot> {
        let raw = nsh_core::storage::Storage::get_item(BOOT_SNAPSHOT_KEY)?;
        let snap: BootSnapshot = serde_json::from_str(&raw).ok()?;
        if snap.user_id.is_nil() {
            return None;
        }
        let saved_origin = normalize_api_origin(&snap.api_base_url);
        if saved_origin.is_empty() {
            return None;
        }
        if let Some(explicit) = live_api::runtime_pinned_api_base_url()
            && saved_origin != normalize_api_origin(&explicit)
        {
            return None;
        }
        #[cfg(target_arch = "wasm32")]
        {
            let web_origin = normalize_api_origin(&live_api::default_api_base_url());
            if !web_origin.is_empty() && saved_origin != web_origin {
                return None;
            }
        }
        Some(snap)
    }
    #[derive(Clone)]
    struct SidebarSnapPatch {
        user_id: Uuid,
        origin: String,
        channels: Option<Vec<ChannelDto>>,
        categories: Option<Vec<ChannelCategoryDto>>,
        notify_levels: Option<HashMap<Uuid, String>>,
    }
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    #[derive(Clone)]
    enum PendingSidebarOp {
        Patch(SidebarSnapPatch),
        PurgeChannel(Uuid),
        ScrubChannelPreview {
            channel_id: Uuid,
            cleared_before_seq: Option<i64>,
            deleted_seq: Option<i64>,
        },
    }
    #[derive(Default)]
    struct SidebarSnapMem {
        clear_gen: u64,
        by_ws: HashMap<Uuid, WorkspaceSidebarSnapshot>,
        revs: HashMap<Uuid, u64>,
        pending_loads: HashMap<Uuid, (u64, Vec<PendingSidebarOp>)>,
        purged_channels: HashSet<Uuid>,
    }
    #[cfg(not(target_arch = "wasm32"))]
    fn replay_pending_sidebar_ops(
        base: Option<WorkspaceSidebarSnapshot>,
        workspace_id: Uuid,
        ops: Vec<PendingSidebarOp>,
    ) -> Option<WorkspaceSidebarSnapshot> {
        let mut cur = base;
        for op in ops {
            match op {
                PendingSidebarOp::Patch(p) => {
                    cur = Some(apply_sidebar_patch(cur, workspace_id, p));
                }
                PendingSidebarOp::PurgeChannel(cid) => {
                    if let Some(ref mut snap) = cur {
                        remove_channel_from_sidebar_snap(snap, cid);
                    }
                }
                PendingSidebarOp::ScrubChannelPreview {
                    channel_id,
                    cleared_before_seq,
                    deleted_seq,
                } => {
                    if let Some(ref mut snap) = cur {
                        scrub_channel_preview_in_sidebar_snap(
                            snap,
                            channel_id,
                            cleared_before_seq,
                            deleted_seq,
                        );
                    }
                }
            }
        }
        cur
    }
    thread_local! {
        static SIDEBAR_SNAP_MEM: std::cell::RefCell<SidebarSnapMem> =
            std::cell::RefCell::new(SidebarSnapMem::default());
    }
    pub(crate) fn sidebar_snap_clear_gen() -> u64 {
        SIDEBAR_SNAP_MEM.with(|cell| cell.borrow().clear_gen)
    }
    fn apply_sidebar_patch(
        existing: Option<WorkspaceSidebarSnapshot>,
        workspace_id: Uuid,
        patch: SidebarSnapPatch,
    ) -> WorkspaceSidebarSnapshot {
        let mut snap = existing
            .filter(|s| {
                s.user_id == patch.user_id
                    && s.workspace_id == workspace_id
                    && normalize_api_origin(&s.api_base_url) == patch.origin
            })
            .unwrap_or(WorkspaceSidebarSnapshot {
                api_base_url: patch.origin.clone(),
                user_id: patch.user_id,
                workspace_id,
                channels: Vec::new(),
                categories: Vec::new(),
                notify_levels: HashMap::new(),
            });
        snap.api_base_url = patch.origin;
        if let Some(chs) = patch.channels {
            snap.channels = chs;
        }
        if let Some(cats) = patch.categories {
            snap.categories = cats;
        }
        if let Some(nvs) = patch.notify_levels {
            snap.notify_levels = nvs;
        }
        snap
    }
    fn persist_sidebar_snap_versioned(
        workspace_id: Uuid,
        cgen: u64,
        rev: u64,
        snap: WorkspaceSidebarSnapshot,
    ) {
        let key = format!("{WS_SIDEBAR_PREFIX}{workspace_id}");
        #[cfg(not(target_arch = "wasm32"))]
        if !cfg!(test) {
            crate::live_api::spawn_app(async move {
                if let Ok(Some(json)) =
                    nsh_core::prelude::blocking(move || serde_json::to_string(&snap).ok()).await
                {
                    let still_current = SIDEBAR_SNAP_MEM.with(|cell| {
                        let mem = cell.borrow();
                        mem.clear_gen == cgen && mem.revs.get(&workspace_id) == Some(&rev)
                    });
                    if still_current {
                        let _ = nsh_core::storage::Storage::set_item(&key, &json);
                    }
                }
            });
            return;
        }
        let _ = (cgen, rev);
        if let Ok(json) = serde_json::to_string(&snap) {
            let _ = nsh_core::storage::Storage::set_item(&key, &json);
        }
    }
    pub(crate) fn read_workspace_sidebar_snapshot_raw(workspace_id: Uuid) -> Option<String> {
        if workspace_id.is_nil() {
            return None;
        }
        nsh_core::storage::Storage::get_item(&format!("{WS_SIDEBAR_PREFIX}{workspace_id}"))
    }
    pub(crate) fn decode_workspace_sidebar_snapshot_raw(
        user_id: Uuid,
        workspace_id: Uuid,
        expected_origin: &str,
        raw: &str,
    ) -> Option<WorkspaceSidebarSnapshot> {
        if user_id.is_nil() || workspace_id.is_nil() || expected_origin.is_empty() {
            return None;
        }
        let snap: WorkspaceSidebarSnapshot = serde_json::from_str(raw).ok()?;
        let snap_origin = normalize_api_origin(&snap.api_base_url);
        (snap.user_id == user_id
            && snap.workspace_id == workspace_id
            && !snap_origin.is_empty()
            && snap_origin == expected_origin)
            .then_some(snap)
    }
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn collect_sidebar_snapshot_raws_for_prewarm() -> (u64, Vec<String>) {
        let cgen = sidebar_snap_clear_gen();
        let ws_ids: Vec<Uuid> = nsh_core::storage::Storage::get_item(WS_SIDEBAR_INDEX_KEY)
            .and_then(|raw| serde_json::from_str(&raw).ok())
            .unwrap_or_default();
        let raws = ws_ids
            .into_iter()
            .filter_map(read_workspace_sidebar_snapshot_raw)
            .collect();
        (cgen, raws)
    }
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn decode_sidebar_snapshots_batch(raws: Vec<String>) -> Vec<WorkspaceSidebarSnapshot> {
        raws.into_iter()
            .filter_map(|raw| serde_json::from_str::<WorkspaceSidebarSnapshot>(&raw).ok())
            .collect()
    }
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn insert_prewarmed_sidebar_snapshots(
        cgen: u64,
        snaps: Vec<WorkspaceSidebarSnapshot>,
    ) {
        let mut scrubbed_writes = Vec::new();
        SIDEBAR_SNAP_MEM.with(|cell| {
            let mut mem = cell.borrow_mut();
            if mem.clear_gen != cgen {
                return;
            }
            for mut snap in snaps {
                if !mem.by_ws.contains_key(&snap.workspace_id)
                    && !mem.pending_loads.contains_key(&snap.workspace_id)
                {
                    let wid = snap.workspace_id;
                    let scrubbed =
                        scrub_purged_channels_from_sidebar_snap(&mut snap, &mem.purged_channels);
                    mem.by_ws.insert(wid, snap.clone());
                    if scrubbed {
                        let rev = mem.revs.entry(wid).or_insert(0);
                        *rev = rev.wrapping_add(1);
                        scrubbed_writes.push((wid, cgen, *rev, snap));
                    }
                }
            }
        });
        for (wid, cgen_w, rev_w, snap) in scrubbed_writes {
            persist_sidebar_snap_versioned(wid, cgen_w, rev_w, snap);
        }
    }
    pub(crate) fn clear_all_boot_snapshots() {
        SIDEBAR_SNAP_MEM.with(|cell| {
            let mut mem = cell.borrow_mut();
            mem.clear_gen = mem.clear_gen.wrapping_add(1);
            mem.by_ws.clear();
            mem.revs.clear();
            mem.pending_loads.clear();
            mem.purged_channels.clear();
        });
        nsh_core::storage::Storage::remove_item(BOOT_SNAPSHOT_KEY);
        if let Some(raw) = nsh_core::storage::Storage::get_item(WS_SIDEBAR_INDEX_KEY)
            && let Ok(ids) = serde_json::from_str::<Vec<Uuid>>(&raw)
        {
            for wid in ids {
                nsh_core::storage::Storage::remove_item(&format!("{WS_SIDEBAR_PREFIX}{wid}"));
                nsh_core::storage::Storage::remove_item(&format!("{WS_NOTIFY_PREFIX}{wid}"));
            }
        }
        nsh_core::storage::Storage::remove_item(WS_SIDEBAR_INDEX_KEY);
        if let Some(raw) = nsh_core::storage::Storage::get_item(WS_NOTIFY_INDEX_KEY)
            && let Ok(ids) = serde_json::from_str::<Vec<Uuid>>(&raw)
        {
            for wid in ids {
                nsh_core::storage::Storage::remove_item(&format!("{WS_NOTIFY_PREFIX}{wid}"));
            }
        }
        nsh_core::storage::Storage::remove_item(WS_NOTIFY_INDEX_KEY);
    }
    fn scrub_channel_preview_in_sidebar_snap(
        snap: &mut WorkspaceSidebarSnapshot,
        channel_id: Uuid,
        cleared_before_seq: Option<i64>,
        deleted_seq: Option<i64>,
    ) -> bool {
        let mut changed = false;
        for ch in &mut snap.channels {
            if ch.id != channel_id {
                continue;
            }
            if let Some(max_seq) = cleared_before_seq
                && max_seq > 0
            {
                if max_seq > ch.cleared_before_seq {
                    ch.cleared_before_seq = max_seq;
                    changed = true;
                }
                if ch.last_seq <= ch.cleared_before_seq {
                    if ch.last_message_preview.is_some()
                        || ch.last_message_at.is_some()
                        || ch.unread_count != 0
                        || ch.unread_mention_count != 0
                    {
                        ch.last_message_preview = None;
                        ch.last_message_at = None;
                        ch.unread_count = 0;
                        ch.unread_mention_count = 0;
                        changed = true;
                    }
                } else if ch
                    .last_message_preview
                    .as_ref()
                    .is_some_and(|p| p.seq <= ch.cleared_before_seq)
                {
                    ch.last_message_preview = None;
                    changed = true;
                }
            }
            if let Some(del_seq) = deleted_seq
                && del_seq > 0
                && ch
                    .last_message_preview
                    .as_ref()
                    .is_some_and(|p| p.seq == del_seq)
            {
                ch.last_message_preview = None;
                changed = true;
            }
        }
        changed
    }
    fn filter_sidebar_snap_json_for_preview_scrub(
        raw: &str,
        channel_id: Uuid,
        cleared_before_seq: Option<i64>,
        deleted_seq: Option<i64>,
    ) -> Option<String> {
        let mut snap: WorkspaceSidebarSnapshot = serde_json::from_str(raw).ok()?;
        scrub_channel_preview_in_sidebar_snap(&mut snap, channel_id, cleared_before_seq, deleted_seq)
            .then(|| serde_json::to_string(&snap).ok())
            .flatten()
    }
    pub(crate) fn scrub_channel_preview_in_persistent_snapshots(
        channel_id: Uuid,
        cleared_before_seq: Option<i64>,
        deleted_seq: Option<i64>,
        extra_workspace_id: Option<Uuid>,
    ) {
        if channel_id.is_nil() || (cleared_before_seq.is_none() && deleted_seq.is_none()) {
            return;
        }
        let mut mem_updates: Vec<(Uuid, u64, u64, WorkspaceSidebarSnapshot)> = Vec::new();
        let mut cached_wids: HashSet<Uuid> = HashSet::new();
        let cgen = SIDEBAR_SNAP_MEM.with(|cell| {
            let mut mem = cell.borrow_mut();
            let cgen = mem.clear_gen;
            let keys: Vec<Uuid> = mem.by_ws.keys().copied().collect();
            for wid in keys {
                cached_wids.insert(wid);
                let changed = mem.by_ws.get_mut(&wid).is_some_and(|s| {
                    scrub_channel_preview_in_sidebar_snap(
                        s,
                        channel_id,
                        cleared_before_seq,
                        deleted_seq,
                    )
                });
                if changed && let Some(snap) = mem.by_ws.get(&wid).cloned() {
                    let rev = mem.revs.entry(wid).or_insert(0);
                    *rev = rev.wrapping_add(1);
                    mem_updates.push((wid, cgen, *rev, snap));
                }
            }
            for (_, ops) in mem.pending_loads.values_mut() {
                ops.push(PendingSidebarOp::ScrubChannelPreview {
                    channel_id,
                    cleared_before_seq,
                    deleted_seq,
                });
            }
            cgen
        });
        for (wid, cgen_u, rev_u, snap) in mem_updates {
            persist_sidebar_snap_versioned(wid, cgen_u, rev_u, snap);
        }
        let mut ws_ids: Vec<Uuid> = nsh_core::storage::Storage::get_item(WS_SIDEBAR_INDEX_KEY)
            .and_then(|raw| serde_json::from_str(&raw).ok())
            .unwrap_or_default();
        if let Some(wid) = extra_workspace_id
            && !wid.is_nil()
            && !ws_ids.contains(&wid)
        {
            ws_ids.push(wid);
        }
        let sidebar_raws: Vec<(Uuid, u64, String, String)> = ws_ids
            .into_iter()
            .filter(|wid| !cached_wids.contains(wid))
            .filter_map(|wid| {
                let key = format!("{WS_SIDEBAR_PREFIX}{wid}");
                let rev = SIDEBAR_SNAP_MEM
                    .with(|cell| cell.borrow().revs.get(&wid).copied().unwrap_or(0));
                nsh_core::storage::Storage::get_item(&key).map(|raw| (wid, rev, key, raw))
            })
            .collect();
        if sidebar_raws.is_empty() {
            return;
        }
        #[cfg(not(target_arch = "wasm32"))]
        if !cfg!(test) {
            crate::live_api::spawn_app(async move {
                let sb_updates = nsh_core::prelude::blocking(move || {
                    let mut sb_out = Vec::new();
                    for (wid, rev, key, raw) in sidebar_raws {
                        if let Some(next) = filter_sidebar_snap_json_for_preview_scrub(
                            &raw,
                            channel_id,
                            cleared_before_seq,
                            deleted_seq,
                        ) {
                            sb_out.push((wid, rev, key, next));
                        }
                    }
                    sb_out
                })
                .await
                .unwrap_or_default();
                for (wid, rev, key, json) in sb_updates {
                    let still_ok = SIDEBAR_SNAP_MEM.with(|cell| {
                        let mem = cell.borrow();
                        mem.clear_gen == cgen
                            && !mem.by_ws.contains_key(&wid)
                            && mem.revs.get(&wid).copied().unwrap_or(0) == rev
                    });
                    if still_ok {
                        let _ = nsh_core::storage::Storage::set_item(&key, &json);
                    }
                }
            });
            return;
        }
        for (wid, rev, key, raw) in sidebar_raws {
            if let Some(next) = filter_sidebar_snap_json_for_preview_scrub(
                &raw,
                channel_id,
                cleared_before_seq,
                deleted_seq,
            ) {
                let still_ok = SIDEBAR_SNAP_MEM.with(|cell| {
                    let mem = cell.borrow();
                    mem.clear_gen == cgen
                        && !mem.by_ws.contains_key(&wid)
                        && mem.revs.get(&wid).copied().unwrap_or(0) == rev
                });
                if still_ok {
                    let _ = nsh_core::storage::Storage::set_item(&key, &next);
                }
            }
        }
    }
    fn remove_channel_from_sidebar_snap(
        snap: &mut WorkspaceSidebarSnapshot,
        channel_id: Uuid,
    ) -> bool {
        let mut changed = false;
        let ch_before = snap.channels.len();
        snap.channels.retain(|c| c.id != channel_id);
        if snap.channels.len() != ch_before {
            changed = true;
        }
        for cat in &mut snap.categories {
            let before = cat.channel_ids.len();
            cat.channel_ids.retain(|id| *id != channel_id);
            if cat.channel_ids.len() != before {
                changed = true;
            }
        }
        if snap.notify_levels.remove(&channel_id).is_some() {
            changed = true;
        }
        changed
    }
    fn scrub_purged_channels_from_sidebar_snap(
        snap: &mut WorkspaceSidebarSnapshot,
        purged_channels: &HashSet<Uuid>,
    ) -> bool {
        let mut changed = false;
        for &cid in purged_channels {
            if remove_channel_from_sidebar_snap(snap, cid) {
                changed = true;
            }
        }
        changed
    }
    pub(crate) fn clear_channel_purged_from_sidebar_snapshots(channel_id: Uuid) {
        if channel_id.is_nil() {
            return;
        }
        SIDEBAR_SNAP_MEM.with(|cell| {
            cell.borrow_mut().purged_channels.remove(&channel_id);
        });
    }
    fn filter_sidebar_snap_json_for_channel(raw: &str, channel_id: Uuid) -> Option<String> {
        let mut snap: WorkspaceSidebarSnapshot = serde_json::from_str(raw).ok()?;
        remove_channel_from_sidebar_snap(&mut snap, channel_id)
            .then(|| serde_json::to_string(&snap).ok())
            .flatten()
    }
    fn filter_notify_snap_json_for_channel(raw: &str, channel_id: Uuid) -> Option<String> {
        let mut snap: WorkspaceNotifySnapshot = serde_json::from_str(raw).ok()?;
        if snap.notify_levels.remove(&channel_id).is_some() {
            serde_json::to_string(&snap).ok()
        } else {
            None
        }
    }
    /// Removes a revoked/deleted channel from all persisted sidebar snapshots
    /// (`channels`, `categories[*].channel_ids`, `notify_levels`) AND removes any
    /// remembered `active_channel_ids` reference from `BootSnapshot`.
    /// Offloads bulk snapshot JSON re-encoding off the UI thread on native builds.
    pub(crate) fn purge_channel_from_persistent_snapshots(
        channel_id: Uuid,
        extra_workspace_id: Option<Uuid>,
    ) {
        if channel_id.is_nil() {
            return;
        }
        let mut mem_updates: Vec<(Uuid, u64, u64, WorkspaceSidebarSnapshot)> = Vec::new();
        let mut cached_wids: HashSet<Uuid> = HashSet::new();
        let cgen = SIDEBAR_SNAP_MEM.with(|cell| {
            let mut mem = cell.borrow_mut();
            let cgen = mem.clear_gen;
            let keys: Vec<Uuid> = mem.by_ws.keys().copied().collect();
            for wid in keys {
                cached_wids.insert(wid);
                let changed = mem
                    .by_ws
                    .get_mut(&wid)
                    .is_some_and(|s| remove_channel_from_sidebar_snap(s, channel_id));
                if changed && let Some(snap) = mem.by_ws.get(&wid).cloned() {
                    let rev = mem.revs.entry(wid).or_insert(0);
                    *rev = rev.wrapping_add(1);
                    mem_updates.push((wid, cgen, *rev, snap));
                }
            }
            mem.purged_channels.insert(channel_id);
            for (_, ops) in mem.pending_loads.values_mut() {
                for op in ops.iter_mut() {
                    if let PendingSidebarOp::Patch(p) = op {
                        if let Some(ref mut chs) = p.channels {
                            chs.retain(|c| c.id != channel_id);
                        }
                        if let Some(ref mut cats) = p.categories {
                            for cat in cats.iter_mut() {
                                cat.channel_ids.retain(|id| *id != channel_id);
                            }
                        }
                        if let Some(ref mut nvs) = p.notify_levels {
                            nvs.remove(&channel_id);
                        }
                    }
                }
                // Record the purge op so when the in-flight async disk decode completes,
                // the decoded raw `base` snapshot also has `channel_id` scrubbed before
                // persisting (F-8dc6bb5571).
                ops.push(PendingSidebarOp::PurgeChannel(channel_id));
            }
            cgen
        });
        for (wid, cgen_u, rev_u, snap) in mem_updates {
            persist_sidebar_snap_versioned(wid, cgen_u, rev_u, snap);
        }
        let mut ws_ids: Vec<Uuid> = nsh_core::storage::Storage::get_item(WS_SIDEBAR_INDEX_KEY)
            .and_then(|raw| serde_json::from_str(&raw).ok())
            .unwrap_or_default();
        if let Some(wid) = extra_workspace_id
            && !wid.is_nil()
            && !ws_ids.contains(&wid)
        {
            ws_ids.push(wid);
        }
        let sidebar_raws: Vec<(Uuid, u64, String, String)> = ws_ids
            .into_iter()
            .filter(|wid| !cached_wids.contains(wid))
            .filter_map(|wid| {
                let key = format!("{WS_SIDEBAR_PREFIX}{wid}");
                let rev = SIDEBAR_SNAP_MEM
                    .with(|cell| cell.borrow().revs.get(&wid).copied().unwrap_or(0));
                nsh_core::storage::Storage::get_item(&key).map(|raw| (wid, rev, key, raw))
            })
            .collect();
        let mut notify_ws_ids: Vec<Uuid> = nsh_core::storage::Storage::get_item(WS_NOTIFY_INDEX_KEY)
            .and_then(|raw| serde_json::from_str(&raw).ok())
            .unwrap_or_default();
        if let Some(wid) = extra_workspace_id
            && !wid.is_nil()
            && !notify_ws_ids.contains(&wid)
        {
            notify_ws_ids.push(wid);
        }
        let notify_raws: Vec<(String, String)> = notify_ws_ids
            .into_iter()
            .filter_map(|wid| {
                let key = format!("{WS_NOTIFY_PREFIX}{wid}");
                nsh_core::storage::Storage::get_item(&key).map(|raw| (key, raw))
            })
            .collect();
        if let Some(raw) = nsh_core::storage::Storage::get_item(BOOT_SNAPSHOT_KEY)
            && let Ok(mut boot) = serde_json::from_str::<BootSnapshot>(&raw)
        {
            let before = boot.active_channel_ids.len();
            boot.active_channel_ids.retain(|_, cid| *cid != channel_id);
            if boot.active_channel_ids.len() != before
                && let Ok(json) = serde_json::to_string(&boot)
            {
                let _ = nsh_core::storage::Storage::set_item(BOOT_SNAPSHOT_KEY, &json);
            }
        }
        #[cfg(not(target_arch = "wasm32"))]
        if !cfg!(test) && (!sidebar_raws.is_empty() || !notify_raws.is_empty()) {
            crate::live_api::spawn_app(async move {
                let (sb_updates, nf_updates) = nsh_core::prelude::blocking(move || {
                    let mut sb_out = Vec::new();
                    for (wid, rev, key, raw) in sidebar_raws {
                        if let Some(next) = filter_sidebar_snap_json_for_channel(&raw, channel_id) {
                            sb_out.push((wid, rev, key, next));
                        }
                    }
                    let mut nf_out = Vec::new();
                    for (key, raw) in notify_raws {
                        if let Some(next) = filter_notify_snap_json_for_channel(&raw, channel_id) {
                            nf_out.push((key, next));
                        }
                    }
                    (sb_out, nf_out)
                })
                .await
                .unwrap_or_default();
                for (wid, rev, key, json) in sb_updates {
                    let still_ok = SIDEBAR_SNAP_MEM.with(|cell| {
                        let mem = cell.borrow();
                        mem.clear_gen == cgen
                            && !mem.by_ws.contains_key(&wid)
                            && mem.revs.get(&wid).copied().unwrap_or(0) == rev
                    });
                    if still_ok {
                        let _ = nsh_core::storage::Storage::set_item(&key, &json);
                    }
                }
                for (key, json) in nf_updates {
                    if sidebar_snap_clear_gen() == cgen {
                        let _ = nsh_core::storage::Storage::set_item(&key, &json);
                    }
                }
            });
            return;
        }
        #[cfg(target_arch = "wasm32")]
        if !sidebar_raws.is_empty() || !notify_raws.is_empty() {
            crate::live_api::spawn_app(async move {
                let perf = web_sys::window().and_then(|w| w.performance());
                let mut t0 = perf.as_ref().map_or(0.0, |p| p.now());
                for (wid, rev, key, raw) in sidebar_raws {
                    if let Some(next) = filter_sidebar_snap_json_for_channel(&raw, channel_id) {
                        let still_ok = SIDEBAR_SNAP_MEM.with(|cell| {
                            let mem = cell.borrow();
                            mem.clear_gen == cgen
                                && !mem.by_ws.contains_key(&wid)
                                && mem.revs.get(&wid).copied().unwrap_or(0) == rev
                        });
                        if still_ok {
                            let _ = nsh_core::storage::Storage::set_item(&key, &next);
                        }
                    }
                    if perf.as_ref().map_or(4.0, |p| p.now() - t0) >= 3.5 {
                        nsh_core::prelude::next_frame().await;
                        t0 = perf.as_ref().map_or(0.0, |p| p.now());
                    }
                }
                for (key, raw) in notify_raws {
                    if let Some(next) = filter_notify_snap_json_for_channel(&raw, channel_id)
                        && sidebar_snap_clear_gen() == cgen
                    {
                        let _ = nsh_core::storage::Storage::set_item(&key, &next);
                    }
                    if perf.as_ref().map_or(4.0, |p| p.now() - t0) >= 3.5 {
                        nsh_core::prelude::next_frame().await;
                        t0 = perf.as_ref().map_or(0.0, |p| p.now());
                    }
                }
            });
            return;
        }
        let _ = cgen;
        for (_, _, key, raw) in sidebar_raws {
            if let Some(next) = filter_sidebar_snap_json_for_channel(&raw, channel_id) {
                let _ = nsh_core::storage::Storage::set_item(&key, &next);
            }
        }
        for (key, raw) in notify_raws {
            if let Some(next) = filter_notify_snap_json_for_channel(&raw, channel_id) {
                let _ = nsh_core::storage::Storage::set_item(&key, &next);
            }
        }
    }
    /// Advances a channel's cached `last_read_seq` and adjusts `unread_count` /
    /// `unread_mention_count` in the in-memory + persistent sidebar snapshot so
    /// switching workspaces or relaunching never flashes stale unread badges.
    pub(crate) fn update_channel_read_in_sidebar_snapshot(
        workspace_id: Uuid,
        channel_id: Uuid,
        confirmed_read_seq: i64,
    ) {
        if workspace_id.is_nil() || channel_id.is_nil() || confirmed_read_seq <= 0 {
            return;
        }
        let apply_dto = |ch: &mut ChannelDto| -> bool {
            if ch.id != channel_id {
                return false;
            }
            let nr = ch.last_read_seq.max(confirmed_read_seq);
            let next_unread = if nr >= ch.last_seq {
                0
            } else {
                ch.unread_count.min((ch.last_seq - nr).max(0))
            };
            let next_mentions = if nr >= ch.last_seq {
                0
            } else {
                ch.unread_mention_count.min((ch.last_seq - nr).max(0))
            };
            if ch.last_read_seq == nr
                && ch.unread_count == next_unread
                && ch.unread_mention_count == next_mentions
            {
                return false;
            }
            ch.last_read_seq = nr;
            ch.unread_count = next_unread;
            ch.unread_mention_count = next_mentions;
            true
        };
        let next_persist = SIDEBAR_SNAP_MEM.with(|cell| {
            let mut mem = cell.borrow_mut();
            let cgen = mem.clear_gen;
            if let Some((_, ops)) = mem.pending_loads.get_mut(&workspace_id) {
                for op in ops.iter_mut() {
                    if let PendingSidebarOp::Patch(p) = op
                        && let Some(ref mut chs) = p.channels
                    {
                        for ch in chs.iter_mut() {
                            let _ = apply_dto(ch);
                        }
                    }
                }
            }
            let mut updated_snap = None;
            if let Some(snap) = mem.by_ws.get_mut(&workspace_id) {
                let mut changed = false;
                for ch in snap.channels.iter_mut() {
                    if apply_dto(ch) {
                        changed = true;
                    }
                }
                if changed {
                    let s = snap.clone();
                    let rev = mem.revs.entry(workspace_id).or_insert(0);
                    *rev = rev.wrapping_add(1);
                    updated_snap = Some((cgen, *rev, s));
                }
            }
            updated_snap
        });
        if let Some((cgen_u, rev_u, snap)) = next_persist {
            persist_sidebar_snap_versioned(workspace_id, cgen_u, rev_u, snap);
        }
    }
    /// Removes a revoked workspace's sidebar snapshot, index entry, and `BootSnapshot`
    /// membership/remembered-channel entries atomically on the engine thread.
    pub(crate) fn purge_workspace_from_persistent_snapshots(workspace_id: Uuid) {
        if workspace_id.is_nil() {
            return;
        }
        SIDEBAR_SNAP_MEM.with(|cell| {
            let mut mem = cell.borrow_mut();
            mem.by_ws.remove(&workspace_id);
            mem.pending_loads.remove(&workspace_id);
            let rev = mem.revs.entry(workspace_id).or_insert(0);
            *rev = rev.wrapping_add(1);
        });
        nsh_core::storage::Storage::remove_item(&format!("{WS_SIDEBAR_PREFIX}{workspace_id}"));
        nsh_core::storage::Storage::remove_item(&format!("{WS_NOTIFY_PREFIX}{workspace_id}"));
        if let Some(raw) = nsh_core::storage::Storage::get_item(WS_NOTIFY_INDEX_KEY)
            && let Ok(mut ids) = serde_json::from_str::<Vec<Uuid>>(&raw)
        {
            let before = ids.len();
            ids.retain(|id| *id != workspace_id);
            if ids.len() != before {
                if ids.is_empty() {
                    nsh_core::storage::Storage::remove_item(WS_NOTIFY_INDEX_KEY);
                } else if let Ok(json) = serde_json::to_string(&ids) {
                    let _ = nsh_core::storage::Storage::set_item(WS_NOTIFY_INDEX_KEY, &json);
                }
            }
        }
        if let Some(raw) = nsh_core::storage::Storage::get_item(WS_SIDEBAR_INDEX_KEY)
            && let Ok(mut ids) = serde_json::from_str::<Vec<Uuid>>(&raw)
        {
            let before = ids.len();
            ids.retain(|id| *id != workspace_id);
            if ids.len() != before {
                if ids.is_empty() {
                    nsh_core::storage::Storage::remove_item(WS_SIDEBAR_INDEX_KEY);
                } else if let Ok(json) = serde_json::to_string(&ids) {
                    let _ = nsh_core::storage::Storage::set_item(WS_SIDEBAR_INDEX_KEY, &json);
                }
            }
        }
        if let Some(raw) = nsh_core::storage::Storage::get_item(BOOT_SNAPSHOT_KEY)
            && let Ok(mut boot) = serde_json::from_str::<BootSnapshot>(&raw)
        {
            let mut changed = false;
            let ws_before = boot.workspaces.len();
            boot.workspaces.retain(|w| w.id != workspace_id);
            if boot.workspaces.len() != ws_before {
                changed = true;
            }
            if boot.active_channel_ids.remove(&workspace_id).is_some() {
                changed = true;
            }
            if boot.active_workspace_id == workspace_id {
                boot.active_workspace_id = boot
                    .workspaces
                    .first()
                    .map_or_else(Uuid::nil, |w| w.id);
                changed = true;
            }
            if changed && let Ok(json) = serde_json::to_string(&boot) {
                let _ = nsh_core::storage::Storage::set_item(BOOT_SNAPSHOT_KEY, &json);
            }
        }
    }
    /// O(1) Engine-thread lookup from the authoritative in-memory sidebar snapshot cache
    /// (zero disk I/O and zero JSON deserialization).
    pub(crate) fn load_workspace_sidebar_snapshot_cached(
        user_id: Uuid,
        workspace_id: Uuid,
        expected_api_base_url: &str,
    ) -> Option<WorkspaceSidebarSnapshot> {
        if user_id.is_nil() || workspace_id.is_nil() {
            return None;
        }
        let expected_origin = normalize_api_origin(expected_api_base_url);
        if expected_origin.is_empty() {
            return None;
        }
        SIDEBAR_SNAP_MEM.with(|cell| {
            let mem = cell.borrow();
            let snap = mem.by_ws.get(&workspace_id)?;
            let snap_origin = normalize_api_origin(&snap.api_base_url);
            (snap.user_id == user_id
                && snap.workspace_id == workspace_id
                && !snap_origin.is_empty()
                && snap_origin == expected_origin)
                .then(|| snap.clone())
        })
    }
    pub(crate) fn load_workspace_sidebar_snapshot(
        user_id: Uuid,
        workspace_id: Uuid,
        expected_api_base_url: &str,
    ) -> Option<WorkspaceSidebarSnapshot> {
        if let Some(hit) =
            load_workspace_sidebar_snapshot_cached(user_id, workspace_id, expected_api_base_url)
        {
            return Some(hit);
        }
        let expected_origin = normalize_api_origin(expected_api_base_url);
        let raw = read_workspace_sidebar_snapshot_raw(workspace_id)?;
        let mut snap =
            decode_workspace_sidebar_snapshot_raw(user_id, workspace_id, &expected_origin, &raw)?;
        let persist = SIDEBAR_SNAP_MEM.with(|cell| {
            let mut mem = cell.borrow_mut();
            let scrubbed =
                scrub_purged_channels_from_sidebar_snap(&mut snap, &mem.purged_channels);
            mem.by_ws.insert(workspace_id, snap.clone());
            if scrubbed {
                let next_rev = {
                    let rev = mem.revs.entry(workspace_id).or_insert(0);
                    *rev = rev.wrapping_add(1);
                    *rev
                };
                Some((mem.clear_gen, next_rev, snap.clone()))
            } else {
                None
            }
        });
        if let Some((cgen, rev, scrubbed_snap)) = persist {
            persist_sidebar_snap_versioned(workspace_id, cgen, rev, scrubbed_snap);
        }
        Some(snap)
    }
    /// Authoritatively merges sidebar snapshot updates in memory and serializes JSON
    /// off the Engine thread with monotonic per-workspace revisions so concurrent calls
    /// (e.g. channels + categories + notification prefs) never clobber newer data with stale writes.
    pub(crate) fn save_workspace_sidebar_snapshot(
        user_id: Uuid,
        workspace_id: Uuid,
        api_base_url: &str,
        channels: Option<Vec<ChannelDto>>,
        categories: Option<Vec<ChannelCategoryDto>>,
        notify_levels: Option<HashMap<Uuid, String>>,
    ) {
        if user_id.is_nil() || workspace_id.is_nil() {
            return;
        }
        let origin = normalize_api_origin(api_base_url);
        if origin.is_empty() {
            return;
        }
        if let Some(ref nvs) = notify_levels {
            save_workspace_notify_levels(user_id, workspace_id, &origin, nvs.clone());
        }
        let mut idx: Vec<Uuid> = nsh_core::storage::Storage::get_item(WS_SIDEBAR_INDEX_KEY)
            .and_then(|raw| serde_json::from_str(&raw).ok())
            .unwrap_or_default();
        idx.retain(|id| *id != workspace_id);
        idx.insert(0, workspace_id);
        let mut evicted_ids = Vec::new();
        while idx.len() > MAX_STORED_WS_SIDEBAR_SNAPS {
            if let Some(evicted) = idx.pop() {
                nsh_core::storage::Storage::remove_item(&format!("{WS_SIDEBAR_PREFIX}{evicted}"));
                evicted_ids.push(evicted);
            }
        }
        if !evicted_ids.is_empty() {
            SIDEBAR_SNAP_MEM.with(|cell| {
                let mut mem = cell.borrow_mut();
                for evicted in evicted_ids {
                    mem.by_ws.remove(&evicted);
                    mem.pending_loads.remove(&evicted);
                    let rev = mem.revs.entry(evicted).or_insert(0);
                    *rev = rev.wrapping_add(1);
                }
            });
        }
        if let Ok(json) = serde_json::to_string(&idx) {
            let _ = nsh_core::storage::Storage::set_item(WS_SIDEBAR_INDEX_KEY, &json);
        }

        let patch = SidebarSnapPatch {
            user_id,
            origin,
            channels,
            categories,
            notify_levels,
        };
        let in_mem = SIDEBAR_SNAP_MEM.with(|cell| cell.borrow().by_ws.contains_key(&workspace_id));
        let existing_raw = if in_mem {
            None
        } else {
            read_workspace_sidebar_snapshot_raw(workspace_id)
        };

        // Fast path: workspace snapshot is already authoritative in RAM (or absent on disk),
        // or we are in a sync test/wasm context where direct decode is fine.
        #[cfg(not(target_arch = "wasm32"))]
        if !cfg!(test) && !in_mem && let Some(raw) = existing_raw {
            // Cold-start miss with existing disk snapshot: decode once off-thread while
            // queuing any concurrent patches and channel purges in chronological FIFO order.
            let spawn_load = SIDEBAR_SNAP_MEM.with(|cell| {
                let mut mem = cell.borrow_mut();
                if let Some((_, ops)) = mem.pending_loads.get_mut(&workspace_id) {
                    ops.push(PendingSidebarOp::Patch(patch));
                    None
                } else {
                    let cgen = mem.clear_gen;
                    let rev = mem.revs.entry(workspace_id).or_insert(0);
                    *rev = rev.wrapping_add(1);
                    let load_rev = *rev;
                    let mut initial_ops: Vec<PendingSidebarOp> = mem
                        .purged_channels
                        .iter()
                        .copied()
                        .map(PendingSidebarOp::PurgeChannel)
                        .collect();
                    initial_ops.push(PendingSidebarOp::Patch(patch));
                    mem.pending_loads
                        .insert(workspace_id, (load_rev, initial_ops));
                    Some((cgen, load_rev))
                }
            });
            if let Some((cgen, load_rev)) = spawn_load {
                crate::live_api::spawn_app(async move {
                    let mut base = nsh_core::prelude::blocking(move || {
                        serde_json::from_str::<WorkspaceSidebarSnapshot>(&raw).ok()
                    })
                    .await
                    .ok()
                    .flatten();
                    let next_write = SIDEBAR_SNAP_MEM.with(|cell| {
                        let mut mem = cell.borrow_mut();
                        if mem.clear_gen != cgen {
                            return None;
                        }
                        let matches_load = mem
                            .pending_loads
                            .get(&workspace_id)
                            .is_some_and(|(r, _)| *r == load_rev);
                        if !matches_load {
                            return None;
                        }
                        if let Some(ref mut b) = base {
                            scrub_purged_channels_from_sidebar_snap(b, &mem.purged_channels);
                        }
                        let (_, ops) = mem.pending_loads.remove(&workspace_id)?;
                        let final_snap = replay_pending_sidebar_ops(base, workspace_id, ops)?;
                        mem.by_ws.insert(workspace_id, final_snap.clone());
                        let rev = mem.revs.entry(workspace_id).or_insert(0);
                        *rev = rev.wrapping_add(1);
                        Some((cgen, *rev, final_snap))
                    });
                    if let Some((cgen_w, rev_w, final_snap)) = next_write {
                        persist_sidebar_snap_versioned(workspace_id, cgen_w, rev_w, final_snap);
                    }
                });
            }
            return;
        }

        let (cgen, rev, snap) = SIDEBAR_SNAP_MEM.with(|cell| {
            let mut mem = cell.borrow_mut();
            let base = mem.by_ws.remove(&workspace_id).or_else(|| {
                existing_raw
                    .as_deref()
                    .and_then(|raw| serde_json::from_str::<WorkspaceSidebarSnapshot>(raw).ok())
                    .map(|mut s| {
                        scrub_purged_channels_from_sidebar_snap(&mut s, &mem.purged_channels);
                        s
                    })
            });
            let next = apply_sidebar_patch(base, workspace_id, patch);
            mem.by_ws.insert(workspace_id, next.clone());
            mem.pending_loads.remove(&workspace_id);
            let next_rev = {
                let rev = mem.revs.entry(workspace_id).or_insert(0);
                *rev = rev.wrapping_add(1);
                *rev
            };
            (mem.clear_gen, next_rev, next)
        });
        persist_sidebar_snap_versioned(workspace_id, cgen, rev, snap);
    }
    pub(crate) fn read_workspace_notify_levels_raw(workspace_id: Uuid) -> Option<String> {
        if workspace_id.is_nil() {
            return None;
        }
        nsh_core::storage::Storage::get_item(&format!("{WS_NOTIFY_PREFIX}{workspace_id}"))
    }
    pub(crate) fn decode_workspace_notify_levels_raw(
        user_id: Uuid,
        workspace_id: Uuid,
        expected_api_base_url: &str,
        raw: &str,
    ) -> Option<HashMap<Uuid, String>> {
        if user_id.is_nil() || workspace_id.is_nil() {
            return None;
        }
        let expected_origin = normalize_api_origin(expected_api_base_url);
        if expected_origin.is_empty() {
            return None;
        }
        let snap: WorkspaceNotifySnapshot = serde_json::from_str(raw).ok()?;
        let snap_origin = normalize_api_origin(&snap.api_base_url);
        (snap.user_id == user_id
            && snap.workspace_id == workspace_id
            && !snap_origin.is_empty()
            && snap_origin == expected_origin)
            .then_some(snap.notify_levels)
    }
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn decode_workspace_notify_levels_batch(
        user_id: Uuid,
        expected_api_base_url: &str,
        raw_entries: Vec<(Uuid, String)>,
    ) -> Vec<(Uuid, HashMap<Uuid, String>)> {
        let mut out = Vec::with_capacity(raw_entries.len());
        for (ws_id, raw) in raw_entries {
            if let Some(levels) =
                decode_workspace_notify_levels_raw(user_id, ws_id, expected_api_base_url, &raw)
            {
                out.push((ws_id, levels));
            }
        }
        out
    }
    /// Reads ONLY the compact cross-workspace notification override map (avoiding full
    /// channel/category sidebar JSON deserialization on the Engine thread).
    pub(crate) fn load_workspace_notify_levels(
        user_id: Uuid,
        workspace_id: Uuid,
        expected_api_base_url: &str,
    ) -> Option<HashMap<Uuid, String>> {
        let raw = read_workspace_notify_levels_raw(workspace_id)?;
        decode_workspace_notify_levels_raw(user_id, workspace_id, expected_api_base_url, &raw)
    }
    /// Persists ONLY the compact cross-workspace notification override map without
    /// read-modify-writing the full `WorkspaceSidebarSnapshot` on the Engine thread.
    pub(crate) fn save_workspace_notify_levels(
        user_id: Uuid,
        workspace_id: Uuid,
        api_base_url: &str,
        notify_levels: HashMap<Uuid, String>,
    ) {
        if user_id.is_nil() || workspace_id.is_nil() {
            return;
        }
        let origin = normalize_api_origin(api_base_url);
        if origin.is_empty() {
            return;
        }
        let snap = WorkspaceNotifySnapshot {
            api_base_url: origin,
            user_id,
            workspace_id,
            notify_levels,
        };
        if let Ok(json) = serde_json::to_string(&snap) {
            let _ = nsh_core::storage::Storage::set_item(
                format!("{WS_NOTIFY_PREFIX}{workspace_id}"),
                &json,
            );
        }
        let mut idx: Vec<Uuid> = nsh_core::storage::Storage::get_item(WS_NOTIFY_INDEX_KEY)
            .and_then(|raw| serde_json::from_str(&raw).ok())
            .unwrap_or_default();
        idx.retain(|id| *id != workspace_id);
        idx.insert(0, workspace_id);
        while idx.len() > MAX_STORED_WS_NOTIFY_SNAPS {
            if let Some(evicted) = idx.pop() {
                nsh_core::storage::Storage::remove_item(&format!("{WS_NOTIFY_PREFIX}{evicted}"));
            }
        }
        if let Ok(json) = serde_json::to_string(&idx) {
            let _ = nsh_core::storage::Storage::set_item(WS_NOTIFY_INDEX_KEY, &json);
        }
    }
    pub(crate) fn category_items_from_dtos(
        mut dtos: Vec<ChannelCategoryDto>,
        collapsed_set: &HashSet<Uuid>,
    ) -> Vec<ChannelCategoryItem> {
        dtos.sort_by_key(|c| (c.kind == "direct", c.sort_order));
        dtos.into_iter()
            .map(|c| ChannelCategoryItem {
                collapsed: collapsed_set.contains(&c.id),
                id: c.id,
                name: c.name,
                kind: c.kind,
                name_is_default: c.name_is_default,
                channel_ids: c.channel_ids,
            })
            .collect()
    }
    pub(crate) fn category_dtos_from_items(items: &[ChannelCategoryItem]) -> Vec<ChannelCategoryDto> {
        items
            .iter()
            .enumerate()
            .map(|(i, c)| ChannelCategoryDto {
                id: c.id,
                name: c.name.clone(),
                kind: c.kind.clone(),
                sort_order: i as i32,
                name_is_default: c.name_is_default,
                channel_ids: c.channel_ids.clone(),
            })
            .collect()
    }
    impl ClientStore {
        pub(crate) fn apply_channel_categories_local(self, dtos: Vec<ChannelCategoryDto>) {
            let collapsed_set = self.collapsed_category_ids.get_untracked();
            let cats = category_items_from_dtos(dtos, &collapsed_set);
            if let Some(def_ch) = cats.iter().find(|c| c.kind == "channels")
                && self.channels_expanded.get_untracked() != !def_ch.collapsed
            {
                self.channels_expanded.set(!def_ch.collapsed);
            }
            if let Some(def_dm) = cats.iter().find(|c| c.kind == "direct")
                && self.dms_expanded.get_untracked() != !def_dm.collapsed
            {
                self.dms_expanded.set(!def_dm.collapsed);
            }
            if self.channel_categories.with_untracked(|cur| *cur != cats) {
                self.channel_categories.set(cats);
            }
        }
        pub(crate) fn persist_categories_cache(self) {
            self.persist_categories_cache_at(None);
        }
        pub(crate) fn persist_categories_cache_at(self, req_seq: Option<u64>) {
            if !self.live_mode.get_untracked() {
                return;
            }
            let Some(uid) = self.current_user_id.get_untracked() else {
                return;
            };
            let ws_id = self.active_workspace_id.get_untracked();
            if ws_id.is_nil() {
                return;
            }
            if !self.workspaces.with_untracked(|ws| ws.iter().any(|w| w.id == ws_id)) {
                return;
            }
            if let Some(seq) = req_seq
                && self.is_workspace_revoked_since(ws_id, seq)
            {
                return;
            }
            let cats = self.channel_categories.get_untracked();
            if cats.is_empty()
                || cats.iter().any(|c| is_local_placeholder_category_id(c.id))
            {
                return;
            }
            let mut dtos = category_dtos_from_items(&cats);
            for cat in &mut dtos {
                cat.channel_ids
                    .retain(|cid| !self.is_channel_currently_purged(*cid));
            }
            let base_url = self.api_base_url.get_untracked();
            save_workspace_sidebar_snapshot(uid, ws_id, &base_url, None, Some(dtos.clone()), None);
            if let Some(seq) = req_seq {
                crate::local_cache::cache_workspace_categories_at(ws_id, dtos, seq);
            } else {
                crate::local_cache::cache_workspace_categories(ws_id, dtos);
            }
        }
        #[cfg(target_arch = "wasm32")]
        pub(crate) fn persist_boot_snapshot_debounced(self) {
            thread_local! {
                static BOOT_SNAP_DEBOUNCE: std::cell::Cell<(u64, bool)> = const { std::cell::Cell::new((0, false)) };
            }
            let should_spawn = BOOT_SNAP_DEBOUNCE.with(|c| {
                let (seq, running) = c.get();
                let next_seq = seq.wrapping_add(1);
                if running {
                    c.set((next_seq, true));
                    false
                } else {
                    c.set((next_seq, true));
                    true
                }
            });
            if should_spawn {
                crate::live_api::spawn_app(async move {
                    loop {
                        let my_seq = BOOT_SNAP_DEBOUNCE.with(|c| c.get().0);
                        nsh_core::prelude::timer(std::time::Duration::from_millis(250)).await;
                        let done = BOOT_SNAP_DEBOUNCE.with(|c| {
                            let (cur, _) = c.get();
                            if cur != my_seq {
                                false
                            } else {
                                c.set((cur, false));
                                true
                            }
                        });
                        if done {
                            self.persist_boot_snapshot();
                            return;
                        }
                    }
                });
            }
        }
        pub fn persist_boot_snapshot(self) {
            if !self.live_mode.get_untracked() {
                return;
            }
            let Some(user_id) = self.current_user_id.get_untracked() else {
                return;
            };
            if user_id.is_nil() {
                return;
            }
            let workspaces = self.workspaces.with_untracked(|ws| {
                ws.iter()
                    .map(|w| BootWorkspaceSnap {
                        id: w.id,
                        name: w.name.clone(),
                        slug: w.slug.clone(),
                        role: w.role.clone(),
                        member_count: w.member_count,
                    })
                    .collect::<Vec<_>>()
            });
            let valid_ws_ids: HashSet<Uuid> = workspaces.iter().map(|w| w.id).collect();
            let raw_active_ws = self.active_workspace_id.get_untracked();
            let active_workspace_id = if !raw_active_ws.is_nil() && valid_ws_ids.contains(&raw_active_ws) {
                raw_active_ws
            } else {
                workspaces.first().map_or_else(Uuid::nil, |w| w.id)
            };
            let active_channel_id = self.active_channel_id.get_untracked();
            if !active_workspace_id.is_nil()
                && !active_channel_id.is_nil()
                && !self.is_channel_currently_purged(active_channel_id)
            {
                self.last_active_channels.with(|m| {
                    m.insert(active_workspace_id, active_channel_id);
                });
            }
            let active_channel_ids: HashMap<Uuid, Uuid> = self.last_active_channels.with(|m| {
                m.retain(|wid, cid| valid_ws_ids.contains(wid) && !self.is_channel_currently_purged(*cid));
                m.clone()
            });
            let (status_emoji, status_text, status_expires_at) =
                match self.active_user_status_untracked() {
                    Some((em, tx, exp)) => (em, tx, exp),
                    None => (String::new(), String::new(), None),
                };
            let snap = BootSnapshot {
                api_base_url: self
                    .api_base_url
                    .get_untracked()
                    .trim()
                    .trim_end_matches('/')
                    .to_string(),
                user_id,
                user_name: self.current_user_name.get_untracked(),
                user_email: self.current_user_email.get_untracked(),
                user_title: self.current_user_title.get_untracked(),
                user_avatar_url: self.current_user_avatar_url.get_untracked(),
                avatar_preset: self.current_avatar_preset.get_untracked(),
                status_emoji,
                status_text,
                status_expires_at,
                active_workspace_id,
                active_channel_ids,
                workspaces,
            };
            if let Ok(json) = serde_json::to_string(&snap) {
                clear_boot_signed_out();
                let _ = nsh_core::storage::Storage::set_item(BOOT_SNAPSHOT_KEY, &json);
            }
        }
    }
    pub fn reactive_avatar(store: ClientStore, name: &str, raw_avatar_url: Option<&str>, size: f32, circle: bool, presence_user_id: Option<Uuid>) -> View {
        let file_id = parse_avatar_file_id(raw_avatar_url);
        if file_id.is_none() && presence_user_id.is_none() { return oarchat_ui::tide_avatar(name, raw_avatar_url, size, circle, None); }
        let name_owned = name.to_string();
        let fallback = file_id.is_none().then(|| raw_avatar_url.map(|s| SharedString::from(s.to_string()))).flatten();
        let retried_epoch = stored(None::<u64>);
        view().w(px(size)).h(px(size)).flex_shrink_0().child(dynamic(move || {
            let cur_epoch = store.media_retry_epoch.get_untracked();
            let url = match file_id {
                Some(fid) => {
                    let hit = store
                        .resolved_avatar_urls
                        .watch(fid)
                        .or_else(|| store.resolved_file_urls.watch((fid, MediaVariant::Original)))
                        .or_else(|| store.resolved_file_urls.watch((fid, MediaVariant::Thumbnail)));
                    if hit.is_none() {
                        let _ = store.session_identity_verified.get();
                        let _ = store.media_retry_epoch.get();
                        live_api::resolve_avatar_media_url(store, fid);
                    }
                    hit
                }
                None => fallback.clone(),
            };
            let online = presence_user_id.map(|uid| store.watch_user_online(uid));
            let on_err: Option<std::rc::Rc<dyn Fn()>> = file_id.map(|fid| {
                std::rc::Rc::new(move || {
                    let already = retried_epoch.with(|r| {
                        let same = *r == Some(cur_epoch);
                        *r = Some(cur_epoch);
                        same
                    });
                    if !already {
                        store.evict_resolved_avatar_url(fid);
                        live_api::resolve_avatar_media_url_priority(store, fid, true);
                    }
                }) as std::rc::Rc<dyn Fn()>
            });
            oarchat_ui::tide_avatar_shared_recoverable(&name_owned, url.as_ref(), size, circle, online, on_err)
        }))
    }
    /// Live-profile-synced avatar widget: reactively follows `resolve_user_avatar_ref`
    /// (live self/member profile updates + initial roster hydration), resolves `file:<uuid>`
    /// with automatic auth/retry recovery, and evicts+retries on decode error.
    pub fn reactive_user_avatar(
        store: ClientStore,
        user_id: Option<Uuid>,
        name: &str,
        fallback_avatar_url: Option<&str>,
        size: f32,
        circle: bool,
        presence_user_id: Option<Uuid>,
    ) -> View {
        let name_owned = name.to_string();
        let fallback_owned = fallback_avatar_url.map(str::to_string);
        let retried = stored(None::<(Uuid, u64)>);
        view().w(px(size)).h(px(size)).flex_shrink_0().child(dynamic(move || {
            let cur_epoch = store.media_retry_epoch.get_untracked();
            let raw = store.resolve_user_avatar_ref(user_id, &name_owned, fallback_owned.as_deref());
            let file_id = parse_avatar_file_id(raw.as_deref());
            let url = store.resolved_avatar_shared(raw.as_deref());
            let online = presence_user_id.map(|uid| store.watch_user_online(uid));
            let on_err: Option<std::rc::Rc<dyn Fn()>> = file_id.map(|fid| {
                std::rc::Rc::new(move || {
                    let key = (fid, cur_epoch);
                    let already = retried.with(|r| {
                        let same = *r == Some(key);
                        *r = Some(key);
                        same
                    });
                    if !already {
                        store.evict_resolved_avatar_url(fid);
                        live_api::resolve_avatar_media_url_priority(store, fid, true);
                    }
                }) as std::rc::Rc<dyn Fn()>
            });
            oarchat_ui::tide_avatar_shared_recoverable(&name_owned, url.as_ref(), size, circle, online, on_err)
        }))
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use nsh_core::geometry::{Points, Size};
    use nsh_engine::EngineConfig;
    use nsh_testing::{Headless, windowed_root};

    #[component]
    fn Batch2StateInvariantsFixture() -> impl IntoElement {
        let store = ClientStore::init_with_fixture(Some("chat_light"));
        let ch_id = store.active_channel_id.get_untracked();
        let me_id = store
            .current_user_id
            .get_untracked()
            .unwrap_or_else(Uuid::new_v4);
        store.current_user_id.set(Some(me_id));

        // U12: open_link_context_menu is mutually exclusive with image/message context menus.
        store.image_context_menu_key.set(Some(11));
        store.context_menu_message_id.set(Some(Uuid::new_v4()));
        store.hover_menu_open.set(true);
        store.open_link_context_menu(42);
        assert_eq!(store.link_context_menu_key.get_untracked(), Some(42));
        assert_eq!(store.image_context_menu_key.get_untracked(), None);
        assert_eq!(store.context_menu_message_id.get_untracked(), None);
        assert!(!store.hover_menu_open.get_untracked());
        store.dismiss_link_context_menu();
        assert_eq!(store.link_context_menu_key.get_untracked(), None);

        // U6: Active draft upload must NOT block saving a message edit in try_send_composer.
        let edit_msg_id = store
            .messages
            .with_untracked(|ms| {
                ms.iter()
                    .find(|m| m.channel_id == ch_id && m.parent_id.is_none())
                    .map(|m| m.id)
            })
            .expect("seed root message");
        store.upload_items.set(vec![ComposerUploadItem {
            id: Uuid::new_v4(),
            name: "draft.png".into(),
            mime: "image/png".into(),
            size_bytes: 128,
            uploaded_bytes: 64,
            phase: ComposerUploadPhase::Uploading,
            progress_pct: Some(50),
            preview_uri: None,
            error_text: None,
            retry_bytes: None,
        }]);
        store.start_composer_edit(edit_msg_id, "edited-while-uploading".into());
        assert!(
            store.try_send_composer(true),
            "U6: message edit save must succeed even while a draft upload is active"
        );
        assert_eq!(
            store.find_message_body_untracked(edit_msg_id).as_deref(),
            Some("edited-while-uploading")
        );
        store.upload_items.set(Vec::new());

        // U9 & U13: close_overlay clears InviteGuest, CreateChannel, and RenameCategory drafts.
        store.guest_invite_email.set("guest@acme.test".into());
        store.guest_invite_name.set("Guest".into());
        store.overlay.set(Some(ActiveOverlay::InviteGuest));
        store.close_overlay();
        assert!(store.guest_invite_email.get_untracked().is_empty());
        assert!(store.guest_invite_name.get_untracked().is_empty());

        store.new_channel_name.set("secret-ch".into());
        store.new_channel_topic.set("topic".into());
        store.new_channel_private.set(true);
        store.new_channel_category_id.set(Some(Uuid::new_v4()));
        store.new_channel_member_ids.set(vec![Uuid::new_v4()]);
        store.new_channel_member_query.set("alice".into());
        store.overlay.set(Some(ActiveOverlay::CreateChannel));
        store.close_overlay();
        assert!(store.new_channel_name.get_untracked().is_empty());
        assert!(store.new_channel_topic.get_untracked().is_empty());
        assert!(!store.new_channel_private.get_untracked());
        assert!(store.new_channel_category_id.get_untracked().is_none());
        assert!(store.new_channel_member_ids.get_untracked().is_empty());
        assert!(store.new_channel_member_query.get_untracked().is_empty());

        store.rename_category_name_input.set("Stale Cat".into());
        store.overlay.set(Some(ActiveOverlay::RenameCategory {
            category_id: Uuid::new_v4(),
            name: "Old".into(),
        }));
        store.close_overlay();
        assert!(store.rename_category_name_input.get_untracked().is_empty());

        // V8: Duplicate/old WS message seq must not bump unread/mention counts, and
        // unfollowed/unmentioned random thread replies must not inflate threads_list/unread.
        let other_ch = store
            .channels
            .with_untracked(|chs| chs.iter().find(|c| c.id != ch_id).map(|c| c.id))
            .expect("second channel");
        update_vec_item(
            store.channels,
            |c| c.id == other_ch,
            |ch| {
                ch.last_seq = 50;
                ch.last_read_seq = 50;
                ch.unread_count = 0;
                ch.mention_count = 0;
            },
        );
        let peer = Uuid::new_v4();
        let now = Utc::now();
        store.apply_ws_event(WsServerEvent::MessageCreated {
            channel_id: other_ch,
            message: Box::new(oarchat_protocol::models::MessageDto {
                id: Uuid::new_v4(),
                channel_id: other_ch,
                parent_id: None,
                sender_id: peer,
                sender_name: "Bob".into(),
                webhook: false,
                seq: 50, // already seen
                body: serde_json::json!({"text": "duplicate replay"}),
                client_msg_id: Uuid::new_v4(),
                created_at: now,
                edited_at: None,
                reactions: Vec::new(),
                mentions: vec![me_id],
                reply_count: 0,
                rank: None,
                pinned: false,
                saved: false,
            }),
            direct_mentions: vec![me_id],
            parent_reply_count: None,
        });
        let (u_after_dup, m_after_dup) = store.channels.with_untracked(|chs| {
            chs.iter()
                .find(|c| c.id == other_ch)
                .map_or((99, 99), |c| (c.unread_count, c.mention_count))
        });
        assert_eq!((u_after_dup, m_after_dup), (0, 0));

        let unfollowed_root = Uuid::new_v4();
        store.apply_ws_event(WsServerEvent::MessageCreated {
            channel_id: other_ch,
            message: Box::new(oarchat_protocol::models::MessageDto {
                id: Uuid::new_v4(),
                channel_id: other_ch,
                parent_id: Some(unfollowed_root),
                sender_id: peer,
                sender_name: "Bob".into(),
                webhook: false,
                seq: 60,
                body: serde_json::json!({"text": "random unfollowed reply"}),
                client_msg_id: Uuid::new_v4(),
                created_at: now,
                edited_at: None,
                reactions: Vec::new(),
                mentions: Vec::new(),
                reply_count: 0,
                rank: None,
                pinned: false,
                saved: false,
            }),
            direct_mentions: Vec::new(),
            parent_reply_count: Some(1),
        });
        assert!(
            !store
                .threads_list
                .with_untracked(|tl| tl.iter().any(|m| m.id == unfollowed_root))
        );
        assert_eq!(
            store
                .thread_unread_counts
                .with_untracked(|m| m.get(&unfollowed_root).copied()),
            None
        );

        // V11 Part A: WS echo while req2 is in flight updates fallback rollback baseline.
        let edit_snap =
            |body: &str, edited: bool, edited_at: Option<DateTime<Utc>>| MessageEditSnapshot {
                body: body.into(),
                edited,
                edited_at,
            };
        let v1_ws = store.begin_message_edit_version(
            edit_msg_id,
            Some(edit_snap("edited-while-uploading", true, Some(now))),
        );
        store.edit_message_body(edit_msg_id, "req1-body".into());
        let v2_ws = store
            .begin_message_edit_version(edit_msg_id, Some(edit_snap("req1-body", true, Some(now))));
        store.edit_message_body(edit_msg_id, "req2-body".into());
        store.apply_ws_event(WsServerEvent::MessageUpdated {
            channel_id: ch_id,
            message: Box::new(oarchat_protocol::models::MessageDto {
                id: edit_msg_id,
                channel_id: ch_id,
                parent_id: None,
                sender_id: me_id,
                sender_name: "Me".into(),
                webhook: false,
                seq: 1,
                body: serde_json::json!({"text": "req1-ws-committed"}),
                client_msg_id: edit_msg_id,
                created_at: now,
                edited_at: Some(now),
                reactions: Vec::new(),
                mentions: Vec::new(),
                reply_count: 0,
                rank: None,
                pinned: false,
                saved: false,
            }),
        });
        assert_eq!(
            store.find_message_body_untracked(edit_msg_id).as_deref(),
            Some("req2-body"),
            "V11: optimistic req2 text stays visible while req2 is in flight"
        );
        assert!(store.rollback_local_message_edit_if_latest(
            edit_msg_id,
            v2_ws,
            Some(edit_snap("edited-while-uploading", true, Some(now))),
        ));
        assert_eq!(
            store.find_message_body_untracked(edit_msg_id).as_deref(),
            Some("req1-ws-committed"),
            "V11: req2 failure rolls back to WS-observed req1 body instead of stale original"
        );
        let _ = v1_ws;

        // V11 Part B: req2 rolls back BEFORE req1 HTTP 200 arrives -> late req1 HTTP 200 aligns body.
        let r1 = store.begin_message_edit_version(
            edit_msg_id,
            Some(edit_snap("req1-ws-committed", true, Some(now))),
        );
        store.edit_message_body(edit_msg_id, "late-r1".into());
        let r2 = store
            .begin_message_edit_version(edit_msg_id, Some(edit_snap("late-r1", true, Some(now))));
        store.edit_message_body(edit_msg_id, "failing-r2".into());
        assert!(store.rollback_local_message_edit_if_latest(
            edit_msg_id,
            r2,
            Some(edit_snap("req1-ws-committed", true, Some(now))),
        ));
        assert_eq!(
            store.find_message_body_untracked(edit_msg_id).as_deref(),
            Some("req1-ws-committed")
        );
        assert!(
            store.confirm_message_edit_version(
                edit_msg_id,
                r1,
                "late-r1-committed".into(),
                true,
                Some(now),
            ),
            "V11: late req1 HTTP 200 after req2 rollback must align body to server-committed text"
        );
        assert_eq!(
            store.find_message_body_untracked(edit_msg_id).as_deref(),
            Some("late-r1-committed")
        );
        assert!(
            !store.confirm_message_edit_version(
                edit_msg_id,
                v1_ws,
                "ancient-superseded".into(),
                true,
                Some(now),
            ),
            "V11: superseded edit version strictly older than last_confirmed must still be rejected"
        );

        // U14: audit_load_error & files_load_error clear on workspace data reset.
        store.audit_load_error.set(Some("network error".into()));
        store.files_load_error.set(Some("timeout".into()));
        store.reset_workspace_data_and_caches(None);
        assert_eq!(store.audit_load_error.get_untracked(), None);
        assert_eq!(store.files_load_error.get_untracked(), None);

        view().child(text("batch2-state-invariants-ok"))
    }

    #[test]
    fn v8_v11_u6_u9_u12_u13_u14_state_invariants() {
        let mut cfg = EngineConfig::new(windowed_root::<Batch2StateInvariantsFixture>());
        cfg.viewport = Size::new(Points(800.0), Points(600.0));
        let mut app = Headless::start(cfg).expect("start Batch2StateInvariantsFixture");
        app.wait_for("batch2-state-invariants-ok")
            .expect("all Batch 2 state invariants passed");
    }

    #[component]
    fn R2AuthBusyResetFixture() -> impl IntoElement {
        let store = ClientStore::init_with_fixture(Some("chat_light"));
        store.auth_stage.set(AuthStage::SignIn);
        store
            .api_base_url
            .set("https://origin-a.example.test".into());

        // 1. Origin switch while auth requests are in flight must clear all 3 busy flags.
        store.auth_loading.set(true);
        store.auth_register_sending_code.set(true);
        store.magic_link_busy.set(true);
        assert!(store.switch_unauthenticated_api_origin("https://origin-b.example.test".into()));
        assert!(!store.auth_loading.get_untracked());
        assert!(!store.auth_register_sending_code.get_untracked());
        assert!(!store.magic_link_busy.get_untracked());

        // 2. wipe_user_scoped_memory_inner must clear all 3 busy flags even when preserving deep-link auth flow.
        store.auth_loading.set(true);
        store.auth_register_sending_code.set(true);
        store.magic_link_busy.set(true);
        store.wipe_user_scoped_memory_inner(true, true, false);
        assert!(!store.auth_loading.get_untracked());
        assert!(!store.auth_register_sending_code.get_untracked());
        assert!(!store.magic_link_busy.get_untracked());

        // 3. apply_auth_response transitioning into Authenticated must clear all 3 busy flags.
        store.auth_loading.set(true);
        store.auth_register_sending_code.set(true);
        store.magic_link_busy.set(true);
        store.apply_auth_response(AuthResponse {
            token: "tok-test".into(),
            refresh_token: String::new(),
            session_id: Uuid::new_v4(),
            expires_at: Utc::now() + chrono::Duration::hours(1),
            refresh_expires_at: Utc::now() + chrono::Duration::days(30),
            user: UserDto {
                id: Uuid::from_u128(0xAA33),
                email: "alice@example.test".into(),
                display_name: "Alice".into(),
                title: None,
                avatar_file_id: None,
                email_verified: true,
                profile_version: 1,
            },
            workspaces: Vec::new(),
        });
        assert_eq!(store.auth_stage.get_untracked(), AuthStage::Authenticated);
        assert!(!store.auth_loading.get_untracked());
        assert!(!store.auth_register_sending_code.get_untracked());
        assert!(!store.magic_link_busy.get_untracked());

        clear_all_boot_snapshots();
        clear_boot_signed_out();
        view().child(text("r2-auth-busy-reset-ok"))
    }

    #[test]
    fn r2_3_auth_busy_flags_reset_on_origin_switch_wipe_and_auth_response() {
        let _guard = crate::tests::GLOBAL_SESSION_STORAGE_TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let mut cfg = EngineConfig::new(windowed_root::<R2AuthBusyResetFixture>());
        cfg.viewport = Size::new(Points(400.0), Points(200.0));
        let mut app = Headless::start(cfg).expect("start R2AuthBusyResetFixture");
        app.wait_for("r2-auth-busy-reset-ok")
            .expect("R2-3 auth busy flag resets passed");
    }

    #[test]
    fn f8dc6bb571_pending_sidebar_load_replays_channel_purge_against_unfiltered_base() {
        let uid = Uuid::from_u128(0xB101);
        let ws = Uuid::from_u128(0xB102);
        let ch_keep = Uuid::from_u128(0xB103);
        let ch_revoked = Uuid::from_u128(0xB104);
        let origin = "https://api.example.test".to_string();
        let mk_ch = |id: Uuid, name: &str| ChannelDto {
            id,
            workspace_id: ws,
            name: name.into(),
            topic: "secret".into(),
            kind: "private".into(),
            created_by: None,
            is_default: false,
            can_manage: false,
            pinned_count: 0,
            last_seq: 10,
            last_read_seq: 10,
            unread_count: 0,
            unread_mention_count: 0,
            last_message_at: Some(Utc::now()),
            last_message_preview: None,
            participants: Vec::new(),
            cleared_before_seq: 0,
            is_group_dm: false,
        };
        let mut base_notify = HashMap::new();
        base_notify.insert(ch_keep, "all".into());
        base_notify.insert(ch_revoked, "mentions".into());
        let base = WorkspaceSidebarSnapshot {
            api_base_url: origin.clone(),
            user_id: uid,
            workspace_id: ws,
            channels: vec![mk_ch(ch_keep, "general"), mk_ch(ch_revoked, "secret-room")],
            categories: vec![ChannelCategoryDto {
                id: Uuid::from_u128(0xB105),
                name: "Channels".into(),
                kind: "default".into(),
                name_is_default: true,
                sort_order: 0,
                channel_ids: vec![ch_keep, ch_revoked],
            }],
            notify_levels: base_notify,
        };
        let mut patched_notify = HashMap::new();
        patched_notify.insert(ch_keep, "muted".into());
        let ops = vec![
            PendingSidebarOp::Patch(SidebarSnapPatch {
                user_id: uid,
                origin: origin.clone(),
                channels: None,
                categories: None,
                notify_levels: Some(patched_notify),
            }),
            PendingSidebarOp::PurgeChannel(ch_revoked),
        ];
        let out = replay_pending_sidebar_ops(Some(base), ws, ops).expect("merged snapshot");
        assert_eq!(out.channels.len(), 1);
        assert_eq!(out.channels[0].id, ch_keep);
        assert_eq!(out.categories[0].channel_ids, vec![ch_keep]);
        assert!(!out.notify_levels.contains_key(&ch_revoked));
    }

    #[test]
    fn mention_name_index_two_pass_prevents_crafted_names_from_shadowing_real_member() {
        let attacker_dollar = Uuid::from_u128(0xC101);
        let attacker_angle = Uuid::from_u128(0xC102);
        let attacker_pipe = Uuid::from_u128(0xC103);
        let attacker_zw = Uuid::from_u128(0xC104);
        let real_alice = Uuid::from_u128(0xC105);

        let mk_mem = |id: Uuid, display_name: &str| MemberItem {
            id,
            display_name: display_name.into(),
            email: format!("{id}@example.test"),
            role: "member".into(),
            title: String::new(),
            status_emoji: None,
            status_text: None,
            status_expires_at: None,
            avatar_url: None,
            online: false,
            last_active: String::new(),
            last_active_at: None,
            deactivated: false,
        };
        // Crafted names sort lexicographically ahead of "Alice" (matching DB order).
        let members = vec![
            mk_mem(attacker_dollar, "$Alice"),
            mk_mem(attacker_angle, "<Alice>"),
            mk_mem(attacker_pipe, "|Alice"),
            mk_mem(attacker_zw, "A\u{200B}lice"),
            mk_mem(real_alice, "Alice"),
        ];
        let idx = MentionNameIndex::build(&members, "Bob");
        assert_eq!(
            idx.match_prefix("Alice hello"),
            Some(("Alice", real_alice)),
            "canonical member name 'Alice' must never be shadowed by derived variants"
        );
        assert_eq!(
            idx.match_prefix("alice hello"),
            Some(("Alice", real_alice)),
            "case-insensitive canonical match must resolve to real Alice"
        );
        assert_eq!(
            idx.match_prefix("$Alice hello"),
            Some(("$Alice", attacker_dollar))
        );
        assert_eq!(
            idx.match_prefix("\u{FF04}Alice hello"),
            Some(("\u{FF04}Alice", attacker_dollar))
        );
    }

    #[component]
    fn SidebarSnapshotPurgeScrubFixture() -> impl IntoElement {
        let store = ClientStore::init_with_fixture(Some("chat_light"));
        clear_all_boot_snapshots();

        let uid = Uuid::from_u128(0xD101);
        let ws = Uuid::from_u128(0xD102);
        let ch_keep = Uuid::from_u128(0xD103);
        let ch_revoked = Uuid::from_u128(0xD104);
        let origin = "https://api.example.test";
        let mk_ch = |id: Uuid, name: &str| ChannelDto {
            id,
            workspace_id: ws,
            name: name.into(),
            topic: String::new(),
            kind: "private".into(),
            created_by: None,
            is_default: false,
            can_manage: false,
            pinned_count: 0,
            last_seq: 5,
            last_read_seq: 5,
            unread_count: 0,
            unread_mention_count: 0,
            last_message_at: Some(Utc::now()),
            last_message_preview: None,
            participants: Vec::new(),
            cleared_before_seq: 0,
            is_group_dm: false,
        };
        let mut init_notify = HashMap::new();
        init_notify.insert(ch_keep, "all".into());
        init_notify.insert(ch_revoked, "mentions".into());
        let raw_unscrubbed = serde_json::to_string(&WorkspaceSidebarSnapshot {
            api_base_url: origin.into(),
            user_id: uid,
            workspace_id: ws,
            channels: vec![mk_ch(ch_keep, "general"), mk_ch(ch_revoked, "secret")],
            categories: vec![ChannelCategoryDto {
                id: Uuid::from_u128(0xD105),
                name: "Channels".into(),
                kind: "default".into(),
                name_is_default: true,
                sort_order: 0,
                channel_ids: vec![ch_keep, ch_revoked],
            }],
            notify_levels: init_notify,
        })
        .unwrap();

        // 1. Cold partial save after purge while disk still has unscrubbed JSON must scrub ch_revoked.
        let key = format!("{WS_SIDEBAR_PREFIX}{ws}");
        let _ = nsh_core::storage::Storage::set_item(&key, &raw_unscrubbed);
        SIDEBAR_SNAP_MEM.with(|cell| {
            let mut mem = cell.borrow_mut();
            mem.by_ws.clear();
            mem.purged_channels.insert(ch_revoked);
        });
        let mut next_notify = HashMap::new();
        next_notify.insert(ch_keep, "muted".into());
        save_workspace_sidebar_snapshot(uid, ws, origin, None, None, Some(next_notify));
        let after_save = load_workspace_sidebar_snapshot(uid, ws, origin).expect("saved snapshot");
        assert_eq!(after_save.channels.len(), 1);
        assert_eq!(after_save.channels[0].id, ch_keep);
        assert_eq!(after_save.categories[0].channel_ids, vec![ch_keep]);
        assert!(!after_save.notify_levels.contains_key(&ch_revoked));

        // 2. Cold load when disk still has unscrubbed JSON must scrub ch_revoked and persist scrubbed disk copy.
        let _ = nsh_core::storage::Storage::set_item(&key, &raw_unscrubbed);
        SIDEBAR_SNAP_MEM.with(|cell| {
            let mut mem = cell.borrow_mut();
            mem.by_ws.clear();
            mem.purged_channels.insert(ch_revoked);
        });
        let loaded = load_workspace_sidebar_snapshot(uid, ws, origin).expect("loaded snapshot");
        assert_eq!(loaded.channels.len(), 1);
        assert_eq!(loaded.channels[0].id, ch_keep);
        assert!(!loaded.notify_levels.contains_key(&ch_revoked));
        let persisted_raw =
            nsh_core::storage::Storage::get_item(&key).expect("scrubbed snapshot persisted");
        let persisted: WorkspaceSidebarSnapshot = serde_json::from_str(&persisted_raw).unwrap();
        assert_eq!(persisted.channels.len(), 1);
        assert_eq!(persisted.channels[0].id, ch_keep);

        // 3. Rejoining the channel via mark_channel_rejoined clears purged_channels so prewarm retains it.
        let _ = nsh_core::storage::Storage::set_item(&key, &raw_unscrubbed);
        store.mark_channel_rejoined(ch_revoked, 42);
        SIDEBAR_SNAP_MEM.with(|cell| {
            cell.borrow_mut().by_ws.clear();
        });
        let cgen = sidebar_snap_clear_gen();
        let decoded = decode_sidebar_snapshots_batch(vec![raw_unscrubbed]);
        insert_prewarmed_sidebar_snapshots(cgen, decoded);
        let rejoined_snap = load_workspace_sidebar_snapshot_cached(uid, ws, origin)
            .expect("prewarmed rejoined snapshot");
        assert!(
            rejoined_snap.channels.iter().any(|c| c.id == ch_revoked),
            "rejoined channel must not be stripped by prewarm after mark_channel_rejoined"
        );

        clear_all_boot_snapshots();
        view().child(text("sidebar-snap-purge-scrub-ok"))
    }

    #[test]
    fn sidebar_snapshot_cold_save_and_load_scrub_purged_channels_and_rejoin_clears_purge() {
        let _guard = crate::tests::GLOBAL_SESSION_STORAGE_TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let mut cfg = EngineConfig::new(windowed_root::<SidebarSnapshotPurgeScrubFixture>());
        cfg.viewport = Size::new(Points(400.0), Points(200.0));
        let mut app = Headless::start(cfg).expect("start SidebarSnapshotPurgeScrubFixture");
        app.wait_for("sidebar-snap-purge-scrub-ok")
            .expect("sidebar snapshot cold save/load purge scrub & rejoin assertions passed");
    }

    #[component]
    fn AppsNavigationAndAccountWipeFixture() -> impl IntoElement {
        let store = ClientStore::init_with_fixture(Some("chat_light"));

        // 1. step_back_workspace_app steps Level-4 BeaconNode -> Level-3 Beacon -> Level-2 Apps Hub.
        store.open_workspace_app(WorkspaceAppId::Beacon);
        store.monitor.mobile_node_open.set(true);
        assert_eq!(store.rail_view.get_untracked(), RailView::Apps);
        assert_eq!(
            store.active_workspace_app.get_untracked(),
            Some(WorkspaceAppId::Beacon)
        );
        assert!(store.monitor.mobile_node_open.get_untracked());

        assert!(
            store.step_back_workspace_app(),
            "first back press from Level-4 BeaconNode must be consumed"
        );
        assert!(
            !store.monitor.mobile_node_open.get_untracked(),
            "first back press must close BeaconNode (Level-4)"
        );
        assert_eq!(
            store.active_workspace_app.get_untracked(),
            Some(WorkspaceAppId::Beacon),
            "first back press must stay on Beacon (Level-3)"
        );

        assert!(
            store.step_back_workspace_app(),
            "second back press from Level-3 Beacon must be consumed"
        );
        assert_eq!(
            store.active_workspace_app.get_untracked(),
            None,
            "second back press must return to Apps Hub (Level-2)"
        );
        assert!(
            !store.step_back_workspace_app(),
            "third back press on Apps Hub must return false so caller exits RailView::Apps"
        );

        // 2. open_apps_hub, open_workspace_app, and switch_workspace reset monitor.mobile_node_open,
        //    and switch_workspace resets apps_search_query & apps_category_filter.
        store.open_workspace_app(WorkspaceAppId::Beacon);
        store.monitor.mobile_node_open.set(true);
        store.open_apps_hub();
        assert!(!store.monitor.mobile_node_open.get_untracked());

        store.open_workspace_app(WorkspaceAppId::Beacon);
        store.monitor.mobile_node_open.set(true);
        store.open_workspace_app(WorkspaceAppId::Pulse);
        assert!(!store.monitor.mobile_node_open.get_untracked());

        let cur_ws = store.active_workspace_id.get_untracked();
        store.apps_search_query.set("beacon".to_string());
        store.apps_category_filter.set(WorkspaceAppCategory::Ops);
        store.monitor.mobile_node_open.set(true);
        store.switch_workspace(cur_ws);
        assert!(!store.monitor.mobile_node_open.get_untracked());
        assert!(store.apps_search_query.get_untracked().is_empty());
        assert_eq!(
            store.apps_category_filter.get_untracked(),
            WorkspaceAppCategory::All
        );

        // 3. wipe_user_scoped_memory_for_account clears all Apps & Monitor/Analytics state.
        store.rail_view.set(RailView::Apps);
        store.active_workspace_app.set(Some(WorkspaceAppId::Beacon));
        store
            .pinned_rail_apps
            .set(vec![WorkspaceAppId::Pulse, WorkspaceAppId::Beacon]);
        store.apps_search_query.set("pulse".to_string());
        store.apps_category_filter.set(WorkspaceAppCategory::Growth);
        store.apps_sidebar_collapsed.set(true);
        store.home_views_folded.set(true);
        store.monitor.mobile_node_open.set(true);
        store
            .monitor
            .modal
            .set(crate::monitor_state::MonitorModal::AddNode);
        store
            .analytics
            .modal
            .set(crate::analytics_state::AnalyticsModal::CreateSite);

        store.wipe_user_scoped_memory_for_account(None, false, false, false);

        assert_eq!(store.rail_view.get_untracked(), RailView::Home);
        assert_eq!(store.active_workspace_app.get_untracked(), None);
        assert!(store.pinned_rail_apps.get_untracked().is_empty());
        assert!(store.apps_search_query.get_untracked().is_empty());
        assert_eq!(
            store.apps_category_filter.get_untracked(),
            WorkspaceAppCategory::All
        );
        assert!(!store.apps_sidebar_collapsed.get_untracked());
        assert!(!store.home_views_folded.get_untracked());
        assert!(!store.monitor.mobile_node_open.get_untracked());
        assert_eq!(
            store.monitor.modal.get_untracked(),
            crate::monitor_state::MonitorModal::None
        );
        assert_eq!(
            store.analytics.modal.get_untracked(),
            crate::analytics_state::AnalyticsModal::None
        );

        // 4. WorkspaceRevoked with no remaining workspace clears active_workspace_app & rail_view.
        let only_ws = Uuid::from_u128(0xAA01);
        store.workspaces.set(vec![WorkspaceItem {
            id: only_ws,
            name: "Solo".into(),
            slug: "solo".into(),
            role: "owner".into(),
            plan: "Free".into(),
            member_count: 1,
        }]);
        store.active_workspace_id.set(only_ws);
        store.rail_view.set(RailView::Apps);
        store.active_workspace_app.set(Some(WorkspaceAppId::Beacon));
        store.monitor.mobile_node_open.set(true);
        store.apply_ws_event(WsServerEvent::WorkspaceRevoked {
            workspace_id: only_ws,
            target_user_id: Uuid::from_u128(0xAA02),
        });
        assert_eq!(store.active_workspace_id.get_untracked(), Uuid::nil());
        assert_eq!(store.active_workspace_app.get_untracked(), None);
        assert_eq!(store.rail_view.get_untracked(), RailView::Home);
        assert!(!store.monitor.mobile_node_open.get_untracked());

        view().child(text("apps-nav-wipe-ok"))
    }

    #[test]
    fn apps_navigation_step_back_wipe_and_workspace_revoke_reset_state() {
        let _guard = crate::tests::GLOBAL_SESSION_STORAGE_TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let mut cfg = EngineConfig::new(windowed_root::<AppsNavigationAndAccountWipeFixture>());
        cfg.viewport = Size::new(Points(400.0), Points(200.0));
        let mut app = Headless::start(cfg).expect("start AppsNavigationAndAccountWipeFixture");
        app.wait_for("apps-nav-wipe-ok")
            .expect("apps navigation, wipe, and workspace revoke assertions passed");
    }

    #[component]
    fn NonRailNavigationAndMountedModalGateFixture() -> impl IntoElement {
        use crate::analytics_state::AnalyticsModal;
        use crate::monitor_state::MonitorModal;

        let store = ClientStore::init_with_fixture(Some("chat_light"));
        let target_ch = store
            .channels
            .with_untracked(|chs| chs.first().map(|c| c.id))
            .unwrap_or_else(Uuid::new_v4);

        let seed_overlays = || {
            store.open_workspace_app(WorkspaceAppId::Beacon);
            store.monitor.mobile_node_open.set(true);
            store.monitor.modal.set(MonitorModal::AddNode);
            store.monitor.more_menu_open.set(true);
            store.analytics.modal.set(AnalyticsModal::CreateSite);
            store.analytics.more_menu_open.set(true);
        };

        // 1. open_settings_index clears Beacon/Pulse modals & popovers while staying in Apps rail.
        seed_overlays();
        store.open_settings_index();
        assert!(store.settings_open.get_untracked());
        assert_eq!(store.monitor.modal.get_untracked(), MonitorModal::None);
        assert!(!store.monitor.more_menu_open.get_untracked());
        assert_eq!(store.analytics.modal.get_untracked(), AnalyticsModal::None);
        assert!(!store.analytics.more_menu_open.get_untracked());
        assert!(
            store.monitor.mobile_node_open.get_untracked(),
            "open_settings_index does not leave Apps rail, so mobile_node_open stays intact"
        );
        store.close_settings();

        // 2. open_settings_section_direct clears Beacon/Pulse modals & popovers.
        seed_overlays();
        store.open_settings_section_direct(SettingsSection::Account);
        assert!(store.settings_open.get_untracked());
        assert_eq!(store.monitor.modal.get_untracked(), MonitorModal::None);
        assert!(!store.monitor.more_menu_open.get_untracked());
        assert_eq!(store.analytics.modal.get_untracked(), AnalyticsModal::None);
        assert!(!store.analytics.more_menu_open.get_untracked());
        store.close_settings();

        // 3. select_channel_internal leaves Apps and clears modals, popovers, AND mobile_node_open.
        seed_overlays();
        store.select_channel(target_ch);
        assert_eq!(store.rail_view.get_untracked(), RailView::Home);
        assert!(!store.monitor.mobile_node_open.get_untracked());
        assert_eq!(store.monitor.modal.get_untracked(), MonitorModal::None);
        assert!(!store.monitor.more_menu_open.get_untracked());
        assert_eq!(store.analytics.modal.get_untracked(), AnalyticsModal::None);
        assert!(!store.analytics.more_menu_open.get_untracked());

        // 4. open_workspace_files leaves Apps and clears modals, popovers, AND mobile_node_open.
        seed_overlays();
        store.open_workspace_files(None);
        assert_eq!(store.rail_view.get_untracked(), RailView::Files);
        assert!(!store.monitor.mobile_node_open.get_untracked());
        assert_eq!(store.monitor.modal.get_untracked(), MonitorModal::None);
        assert!(!store.monitor.more_menu_open.get_untracked());
        assert_eq!(store.analytics.modal.get_untracked(), AnalyticsModal::None);
        assert!(!store.analytics.more_menu_open.get_untracked());

        // 5. step_back_workspace_app clears modals, popovers, and mobile_node_open at Level-4 and Level-3.
        seed_overlays();
        assert!(store.step_back_workspace_app());
        assert_eq!(
            store.active_workspace_app.get_untracked(),
            Some(WorkspaceAppId::Beacon)
        );
        assert!(!store.monitor.mobile_node_open.get_untracked());
        assert_eq!(store.monitor.modal.get_untracked(), MonitorModal::None);
        assert!(!store.monitor.more_menu_open.get_untracked());
        assert_eq!(store.analytics.modal.get_untracked(), AnalyticsModal::None);
        assert!(!store.analytics.more_menu_open.get_untracked());

        store.monitor.modal.set(MonitorModal::AddNode);
        store.monitor.more_menu_open.set(true);
        store.analytics.modal.set(AnalyticsModal::Embed);
        store.analytics.more_menu_open.set(true);
        assert!(store.step_back_workspace_app());
        assert_eq!(store.active_workspace_app.get_untracked(), None);
        assert!(!store.monitor.mobile_node_open.get_untracked());
        assert_eq!(store.monitor.modal.get_untracked(), MonitorModal::None);
        assert!(!store.monitor.more_menu_open.get_untracked());
        assert_eq!(store.analytics.modal.get_untracked(), AnalyticsModal::None);
        assert!(!store.analytics.more_menu_open.get_untracked());

        // 5b. Additional non-Rail transitions (jump_to_message same-channel, notification target,
        // support deep link, mention_member_in_composer from rail, and re-entering same app from
        // outside RailView::Apps) must also clear transient Beacon/Pulse overlays.
        let active_cid = store.active_channel_id.get_untracked();
        let sample_msg = Uuid::new_v4();

        // jump_to_message (!need_switch)
        store.open_workspace_app(WorkspaceAppId::Beacon);
        store.monitor.modal.set(MonitorModal::AddNode);
        store.monitor.mobile_node_open.set(true);
        store.analytics.modal.set(AnalyticsModal::ShareChannel);
        store.jump_to_message(active_cid, sample_msg);
        assert_eq!(store.monitor.modal.get_untracked(), MonitorModal::None);
        assert!(!store.monitor.mobile_node_open.get_untracked());
        assert_eq!(store.analytics.modal.get_untracked(), AnalyticsModal::None);

        // navigate_to_notification_target
        store.open_workspace_app(WorkspaceAppId::Pulse);
        store.analytics.modal.set(AnalyticsModal::Embed);
        store.monitor.modal.set(MonitorModal::AddNode);
        store.monitor.mobile_node_open.set(true);
        store.navigate_to_notification_target(active_cid, None, Uuid::nil());
        assert_eq!(store.monitor.modal.get_untracked(), MonitorModal::None);
        assert!(!store.monitor.mobile_node_open.get_untracked());
        assert_eq!(store.analytics.modal.get_untracked(), AnalyticsModal::None);

        // consume_pending_support_deep_link_if_ready
        let ws_now = store.active_workspace_id.get_untracked();
        store.open_workspace_app(WorkspaceAppId::Beacon);
        store.monitor.modal.set(MonitorModal::AddNode);
        store.monitor.mobile_node_open.set(true);
        store.analytics.modal.set(AnalyticsModal::ApiTokens);
        store.handle_support_push_deep_link(ws_now, Uuid::new_v4());
        assert_eq!(store.monitor.modal.get_untracked(), MonitorModal::None);
        assert!(!store.monitor.mobile_node_open.get_untracked());
        assert_eq!(store.analytics.modal.get_untracked(), AnalyticsModal::None);

        // mention_member_in_composer (was_rail)
        store.open_workspace_app(WorkspaceAppId::Beacon);
        store.monitor.modal.set(MonitorModal::AddNode);
        store.monitor.mobile_node_open.set(true);
        store.analytics.modal.set(AnalyticsModal::Embed);
        store.mention_member_in_composer(Uuid::new_v4(), "Alice".to_string());
        assert_eq!(store.monitor.modal.get_untracked(), MonitorModal::None);
        assert!(!store.monitor.mobile_node_open.get_untracked());
        assert_eq!(store.analytics.modal.get_untracked(), AnalyticsModal::None);

        // open_workspace_app re-entering same app from outside RailView::Apps
        store.open_workspace_app(WorkspaceAppId::Beacon);
        store.monitor.modal.set(MonitorModal::AddNode);
        store.monitor.created_token_once.set(Some((
            "srv".to_string(),
            "ocm_live_secret".to_string(),
            "https://example.com".to_string(),
        )));
        store.rail_view.set(RailView::Home);
        store.open_workspace_app(WorkspaceAppId::Beacon);
        assert_eq!(store.monitor.modal.get_untracked(), MonitorModal::None);
        assert!(store.monitor.created_token_once.get_untracked().is_none());

        // 6. Mounted-state modal helpers gate strictly on active surface, overlay, and non-guest role.
        store.open_workspace_app(WorkspaceAppId::Beacon);
        store.monitor.modal.set(MonitorModal::AddNode);
        assert!(store.has_mounted_beacon_modal());
        assert!(store.has_mounted_beacon_modal_untracked());
        assert!(!store.has_mounted_pulse_modal());

        store.settings_open.set(true);
        assert!(!store.has_mounted_beacon_modal());
        assert!(!store.has_mounted_beacon_modal_untracked());
        store.settings_open.set(false);

        store.command_palette_open.set(true);
        assert!(!store.has_mounted_beacon_modal());
        assert!(!store.has_mounted_beacon_modal_untracked());
        store.command_palette_open.set(false);

        store.rail_view.set(RailView::Home);
        assert!(!store.has_mounted_beacon_modal());
        store.rail_view.set(RailView::Apps);
        assert!(store.has_mounted_beacon_modal());

        store.open_workspace_app(WorkspaceAppId::Pulse);
        store.analytics.modal.set(AnalyticsModal::ApiTokens);
        assert!(store.has_mounted_pulse_modal());
        assert!(store.has_mounted_pulse_modal_untracked());
        assert!(!store.has_mounted_beacon_modal());

        // Legacy RailView::Analytics also mounts Pulse.
        store.rail_view.set(RailView::Analytics);
        store.active_workspace_app.set(None);
        assert!(store.has_mounted_pulse_modal());
        assert!(store.has_mounted_pulse_modal_untracked());

        // Guest role suppresses both Beacon and Pulse mounted checks.
        let ws_id = store.active_workspace_id.get_untracked();
        store.workspaces.update(|ws| {
            for w in ws.iter_mut() {
                if w.id == ws_id {
                    w.role = "guest".to_string();
                }
            }
        });
        if let Some(uid) = store.current_user_id.get_untracked() {
            store.members.update(|ms| {
                for m in ms.iter_mut() {
                    if m.id == uid {
                        m.role = "guest".to_string();
                    }
                }
            });
        }
        store.rail_view.set(RailView::Apps);
        store.active_workspace_app.set(Some(WorkspaceAppId::Beacon));
        store.monitor.modal.set(MonitorModal::AddNode);
        assert!(!store.has_mounted_beacon_modal());
        assert!(!store.has_mounted_beacon_modal_untracked());
        store.active_workspace_app.set(Some(WorkspaceAppId::Pulse));
        assert!(!store.has_mounted_pulse_modal());
        assert!(!store.has_mounted_pulse_modal_untracked());

        // Single-flight native picker guard blocks concurrent double-taps and releases on drop.
        assert!(!store.native_picker_in_flight.get_untracked());
        let first_guard = store
            .try_acquire_native_picker_guard()
            .expect("first native picker acquisition must succeed");
        assert!(store.native_picker_in_flight.get_untracked());
        assert!(
            store.try_acquire_native_picker_guard().is_none(),
            "concurrent second picker trigger while active must be rejected"
        );
        drop(first_guard);
        assert!(
            !store.native_picker_in_flight.get_untracked(),
            "dropping NativePickerGuard must immediately release in-flight flag"
        );
        let second_guard = store
            .try_acquire_native_picker_guard()
            .expect("subsequent picker acquisition after dismissal must succeed");
        drop(second_guard);
        assert!(!store.native_picker_in_flight.get_untracked());

        view().child(text("non-rail-nav-mounted-modal-ok"))
    }

    #[test]
    fn non_rail_navigation_clears_workspace_app_overlays_and_gates_mounted_modals() {
        let _guard = crate::tests::GLOBAL_SESSION_STORAGE_TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let mut cfg =
            EngineConfig::new(windowed_root::<NonRailNavigationAndMountedModalGateFixture>());
        cfg.viewport = Size::new(Points(400.0), Points(200.0));
        let mut app =
            Headless::start(cfg).expect("start NonRailNavigationAndMountedModalGateFixture");
        app.wait_for("non-rail-nav-mounted-modal-ok").expect(
            "non-rail navigation overlay clearing and mounted modal gate assertions passed",
        );
    }
}
