use crate::composer_editor::{
    ComposerPluginEvent, ComposerRichHandle, bind_composer_rich_lifecycle,
    composer_code_context_bar, composer_rich_editor_view, composer_table_context_bar,
};
use crate::state::{
    ActiveOverlay, AttachmentItem, ClientStore, ComposerEditorAction, ComposerScope, DraftMention,
    MAX_ATTACHMENTS_PER_MSG,
};
use nsh_core::file_dialog::FileFilter;
use nsh_core::{
    element::{LinkedSignal, input, linked_signal},
    keymap::When,
    prelude::*,
};
use oarchat_markdown::{ALL_FORMATTING_MODES, MarkdownMode, apply_markdown};
use oarchat_protocol::Utf16Offset;
use oarchat_theme::{OpsToastTone, TideFontFamilies, TideRadius as R};
use oarchat_ui::{
    OarChatScrollExt, TideAdaptivePalette as P, TideIcon as I, ViewportProfile, enter_bar_up,
    enter_popover, enter_surface_fade, oarchat_tooltip, tide_icon, ui_col, ui_pressable, ui_row,
    ui_txt,
};
use std::{rc::Rc, sync::Arc};
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ComposerBlockKind {
    CodeFence,
    Quote,
    Heading,
    BulletList,
    NumberedList,
    Table,
    Callout,
    Details,
    MathBlock,
    Meet,
    Status,
    Dnd,
    Me,
    Remind,
    Note,
    Issue,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SnippetDraftAction {
    ClearAll,
    StripExisting,
    KeepUntouched,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct PastedAttachmentInput<'a> {
    pub name: &'a str,
    pub mime: &'a str,
    pub data: &'a [u8],
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PendingSourcePaste {
    pub start_u16: usize,
    pub raw_pasted: String,
    pub replacement: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MentionChoice {
    BroadcastAll {
        label: String,
        subtitle: String,
    },
    Member {
        id: Uuid,
        display_name: String,
        title: String,
        status_label: Option<String>,
        avatar_url: Option<String>,
    },
}

#[derive(Clone, Copy)]
struct SlashSpec {
    kind: ComposerBlockKind,
    id: &'static str,
    icon: I,
    tk: &'static str,
    dk: &'static str,
    hint: &'static str,
    aliases: &'static [&'static str],
}

#[derive(Clone)]
enum SlashNavItem {
    Builtin(SlashSpec),
    Custom(oarchat_protocol::CustomSlashCommandDto),
}

const SLASH_MODES: [SlashSpec; 16] = [
    SlashSpec {
        kind: ComposerBlockKind::Issue,
        id: "slash-menu-item-issue",
        icon: I::Issues,
        tk: "slashCommandIssue",
        dk: "slashCommandIssueDesc",
        hint: "/issue",
        aliases: &["issue", "issues", "task", "bug", "ticket", "linear"],
    },
    SlashSpec {
        kind: ComposerBlockKind::Remind,
        id: "slash-menu-item-remind",
        icon: I::Clock,
        tk: "slashCommandRemind",
        dk: "slashCommandRemindDesc",
        hint: "/remind",
        aliases: &["remind", "reminder", "schedule", "timer", "alarm"],
    },
    SlashSpec {
        kind: ComposerBlockKind::Status,
        id: "slash-menu-item-status",
        icon: I::Smile,
        tk: "slashCommandStatus",
        dk: "slashCommandStatusDesc",
        hint: "/status",
        aliases: &["status", "away", "busy", "focus"],
    },
    SlashSpec {
        kind: ComposerBlockKind::Dnd,
        id: "slash-menu-item-dnd",
        icon: I::Moon,
        tk: "slashCommandDnd",
        dk: "slashCommandDndDesc",
        hint: "/dnd",
        aliases: &["dnd", "mute", "quiet", "focus", "snooze"],
    },
    SlashSpec {
        kind: ComposerBlockKind::Note,
        id: "slash-menu-item-note",
        icon: I::Lock,
        tk: "slashCommandNote",
        dk: "slashCommandNoteDesc",
        hint: "/note",
        aliases: &["note", "internal", "private", "staff"],
    },
    SlashSpec {
        kind: ComposerBlockKind::Me,
        id: "slash-menu-item-me",
        icon: I::Sparkles,
        tk: "slashCommandMe",
        dk: "slashCommandMeDesc",
        hint: "/me",
        aliases: &["me", "action"],
    },
    SlashSpec {
        kind: ComposerBlockKind::Meet,
        id: "slash-menu-item-meet",
        icon: I::Video,
        tk: "slashCommandMeet",
        dk: "slashCommandMeetDesc",
        hint: "/meet",
        aliases: &["meet", "meeting", "video", "call", "zoom", "jitsi", "teams"],
    },
    SlashSpec {
        kind: ComposerBlockKind::CodeFence,
        id: "slash-menu-item-code",
        icon: I::Code,
        tk: "slashCommandCode",
        dk: "slashCommandCodeDesc",
        hint: "```",
        aliases: &["code", "codeblock", "fence", "pre", "c"],
    },
    SlashSpec {
        kind: ComposerBlockKind::Quote,
        id: "slash-menu-item-quote",
        icon: I::Quote,
        tk: "slashCommandQuote",
        dk: "slashCommandQuoteDesc",
        hint: ">",
        aliases: &["quote", "blockquote", "q"],
    },
    SlashSpec {
        kind: ComposerBlockKind::Heading,
        id: "slash-menu-item-heading",
        icon: I::Heading,
        tk: "slashCommandHeading",
        dk: "slashCommandHeadingDesc",
        hint: "###",
        aliases: &["heading", "header", "title", "h", "h1", "h2", "h3"],
    },
    SlashSpec {
        kind: ComposerBlockKind::BulletList,
        id: "slash-menu-item-ul",
        icon: I::ListBulleted,
        tk: "slashCommandBulleted",
        dk: "slashCommandBulletedDesc",
        hint: "-",
        aliases: &["ul", "bullet", "list", "unordered"],
    },
    SlashSpec {
        kind: ComposerBlockKind::NumberedList,
        id: "slash-menu-item-ol",
        icon: I::ListNumbered,
        tk: "slashCommandNumbered",
        dk: "slashCommandNumberedDesc",
        hint: "1.",
        aliases: &["ol", "number", "numbered", "ordered", "1"],
    },
    SlashSpec {
        kind: ComposerBlockKind::Table,
        id: "slash-menu-item-table",
        icon: I::Table,
        tk: "slashCommandTable",
        dk: "slashCommandTableDesc",
        hint: "| |",
        aliases: &["table", "tbl", "grid", "csv", "t"],
    },
    SlashSpec {
        kind: ComposerBlockKind::Callout,
        id: "slash-menu-item-callout",
        icon: I::Info,
        tk: "slashCommandCallout",
        dk: "slashCommandCalloutDesc",
        hint: "[!NOTE]",
        aliases: &["callout", "alert", "tip", "warn", "warning"],
    },
    SlashSpec {
        kind: ComposerBlockKind::Details,
        id: "slash-menu-item-details",
        icon: I::ChevronDown,
        tk: "slashCommandDetails",
        dk: "slashCommandDetailsDesc",
        hint: "spoiler",
        aliases: &["details", "spoiler", "collapse", "fold", "toggle"],
    },
    SlashSpec {
        kind: ComposerBlockKind::MathBlock,
        id: "slash-menu-item-math",
        icon: I::Sigma,
        tk: "slashCommandMath",
        dk: "slashCommandMathDesc",
        hint: "$$",
        aliases: &["math", "latex", "tex", "formula", "eq"],
    },
];

const MEDIA_PICK_EXTS: &[&str] = &[
    "png", "jpg", "jpeg", "gif", "webp", "heic", "heif", "avif", "bmp", "mp4", "mov", "m4v",
    "webm", "mkv", "avi", "wmv", "mpg", "mpeg", "flv", "3gp", "3g2", "mts", "m2ts", "ogv",
];

#[cfg(not(target_arch = "wasm32"))]
const APPLE_PACKAGE_EXTS: &[&str] = &[
    "pages",
    "numbers",
    "key",
    "rtfd",
    "app",
    "bundle",
    "pkg",
    "framework",
    "kext",
    "xcodeproj",
    "xcworkspace",
    "playground",
];

async fn picked_files_to_candidates_offloaded(
    picked: Vec<nsh_core::picker::PickedFile>,
    max_upload_bytes: u64,
) -> Vec<crate::live_api_ext::PendingUploadCandidate> {
    #[cfg(not(target_arch = "wasm32"))]
    {
        nsh_core::prelude::blocking(move || picked_files_to_candidates(picked, max_upload_bytes))
            .await
            .unwrap_or_default()
    }
    #[cfg(target_arch = "wasm32")]
    {
        picked_files_to_candidates(picked, max_upload_bytes)
    }
}

macro_rules! comp_fns {
    ($($(#[$m:meta])* $vis:vis fn $n:ident($($a:tt)*) $(-> $r:ty)? => $b:expr;)*) => {
        $($(#[$m])* $vis fn $n($($a)*) $(-> $r)? { $b })*
    };
}

comp_fns! {
    pub fn utf16_to_byte_offset(text: &str, utf16_offset: usize) -> usize => {
        let mut seen = 0usize;
        for (bi, ch) in text.char_indices() {
            if seen >= utf16_offset { return bi; }
            seen += ch.len_utf16();
        }
        text.len()
    };
    pub fn apply_markdown_format(draft: &str, sel: (usize, usize), prefix: &str, suffix: &str, placeholder: &str) -> String => {
        let (sr, er) = (sel.0.min(sel.1), sel.0.max(sel.1));
        let (s, e) = (utf16_to_byte_offset(draft, sr), utf16_to_byte_offset(draft, er));
        if s < e && e <= draft.len() {
            format!("{}{prefix}{}{suffix}{}", &draft[..s], &draft[s..e], &draft[e..])
        } else {
            let at = if sr == 0 && er == 0 && !draft.is_empty() { draft.len() } else { s.min(draft.len()) };
            format!("{}{prefix}{placeholder}{suffix}{}", &draft[..at], &draft[at..])
        }
    };
    fn format_block_snippet(before: &str, selected: &str, kind: ComposerBlockKind) -> String => {
        let nl = if !before.is_empty() && !before.ends_with('\n') { "\n" } else { "" };
        match kind {
            ComposerBlockKind::CodeFence if selected.is_empty() => format!("{nl}```\n\n```"),
            ComposerBlockKind::CodeFence => format!("{nl}```\n{selected}\n```"),
            ComposerBlockKind::Quote => format!("{nl}> {selected}"),
            ComposerBlockKind::Heading => format!("{nl}### {selected}"),
            ComposerBlockKind::BulletList => format!("{nl}- {selected}"),
            ComposerBlockKind::NumberedList => format!("{nl}1. {selected}"),
            ComposerBlockKind::Table => format!("{nl}| Col 1 | Col 2 | Col 3 |\n| --- | --- | --- |\n|  |  |  |"),
            ComposerBlockKind::Callout => format!("{nl}> [!NOTE]\n> {selected}"),
            ComposerBlockKind::Details => format!("{nl}```spoiler\n{selected}\n```"),
            ComposerBlockKind::MathBlock => format!("{nl}$$\n{selected}\n$$"),
            ComposerBlockKind::Meet if selected.is_empty() => "/meet ".to_string(),
            ComposerBlockKind::Meet => format!("/meet {selected}"),
            ComposerBlockKind::Status if selected.is_empty() => "/status ".to_string(),
            ComposerBlockKind::Status => format!("/status {selected}"),
            ComposerBlockKind::Dnd if selected.is_empty() => "/dnd 30m".to_string(),
            ComposerBlockKind::Dnd => format!("/dnd {selected}"),
            ComposerBlockKind::Me if selected.is_empty() => "/me ".to_string(),
            ComposerBlockKind::Me => format!("/me {selected}"),
            ComposerBlockKind::Remind if selected.is_empty() => "/remind 10m ".to_string(),
            ComposerBlockKind::Remind => format!("/remind 10m {selected}"),
            ComposerBlockKind::Note if selected.is_empty() => "/note ".to_string(),
            ComposerBlockKind::Note => format!("/note {selected}"),
            ComposerBlockKind::Issue if selected.is_empty() => "/issue ".to_string(),
            ComposerBlockKind::Issue => format!("/issue {selected}"),
        }
    };
    pub fn apply_block_format(draft: &str, sel: (usize, usize), kind: ComposerBlockKind) -> String => {
        let (sr, er) = (sel.0.min(sel.1), sel.0.max(sel.1));
        let (s, e) = (utf16_to_byte_offset(draft, sr), utf16_to_byte_offset(draft, er));
        let has_sel = s < e && e <= draft.len();
        let selected = if has_sel { &draft[s..e] } else { "" };
        let at = if has_sel { s } else if sr == 0 && er == 0 && !draft.is_empty() { draft.len() } else { s.min(draft.len()) };
        let (before, after) = (&draft[..at], &draft[if has_sel { e } else { at }..]);
        let blk = format_block_snippet(before, selected, kind);
        format!("{before}{blk}{after}")
    };
    fn shift_draft_mentions(store: ClientStore, span_start_u16: usize, span_end_u16: usize, delta_u16: isize) => {
        if store.composer_mentions.with_untracked(Vec::is_empty) {
            return;
        }
        store.composer_mentions.update(|ms| {
            ms.retain(|m| {
                let ms_s = m.start.0 as usize;
                let ms_e = ms_s.saturating_add(m.length.0 as usize);
                ms_e <= span_start_u16 || ms_s >= span_end_u16
            });
            for m in ms.iter_mut() {
                let ms_s = m.start.0 as usize;
                if ms_s >= span_end_u16 {
                    let shifted = (ms_s as isize + delta_u16).max(0) as u32;
                    m.start = Utf16Offset(shifted);
                }
            }
        });
    };
    fn cancel_editing_in_composer(store: ClientStore) => {
        store.cancel_editing_in_composer();
    };
    pub fn apply_source_slash_block(store: ClientStore, kind: ComposerBlockKind) => {
        let cur = store.composer_draft.get_untracked();
        let sel = store.composer_selection.get_untracked();
        if let Some((sp, caret_b, _)) = source_slash_query_at_caret(&cur, sel) {
            let (before, after) = (&cur[..sp], &cur[caret_b..]);
            let blk = format_block_snippet(before, "", kind);
            let next = format!("{before}{blk}{after}");
            let before_u16 = before.encode_utf16().count();
            let old_caret_u16 = cur[..caret_b].encode_utf16().count();
            let new_caret_u16 = before_u16 + blk.encode_utf16().count();
            let delta = new_caret_u16 as isize - old_caret_u16 as isize;
            shift_draft_mentions(store, before_u16, old_caret_u16, delta);
            if store.editing_message_id.get_untracked().is_none() {
                store.draft_dirty.replace(true);
            }
            batch(|| {
                store.composer_draft.set(next);
                store.composer_selection.set((new_caret_u16, new_caret_u16));
            });
            return;
        }
        apply_composer_block(store, kind);
    };
    fn is_broadcast_mention_word_after(ch: char) -> bool => {
        ch.is_ascii_alphanumeric() || ch == '_' || ('\u{4E00}'..='\u{9FFF}').contains(&ch)
    };
    fn matches_broadcast_mention_prefix(s: &str) -> Option<&'static str> => {
        // Unicode-escaped CJK broadcast token to comply with `oarchat-design-guard` zero-raw-CJK rule.
        const BROADCAST_ALL_ZH: &str = "\u{6240}\u{6709}\u{4EBA}";
        [BROADCAST_ALL_ZH, "all", "everyone"].into_iter().find(|&kw| {
            s.len() >= kw.len()
                && s.is_char_boundary(kw.len())
                && s[..kw.len()].eq_ignore_ascii_case(kw)
                && !s[kw.len()..]
                    .chars()
                    .next()
                    .is_some_and(is_broadcast_mention_word_after)
        })
    };
    fn neutralize_mention_urls(s: &str) -> String => {
        // X-6231267110: Neutralize `://` scheme separators and `www.` domain prefixes so remote
        // display names like `https://phish.example` or `www.evil.example` cannot inject clickable
        // autolinked hyperlinks when inserted into markdown or WYSIWYG drafts.
        let mut out = s.replace("://", ":\u{FF0F}\u{FF0F}");
        let mut rebuilt = String::with_capacity(out.len());
        let bytes = out.as_bytes();
        let mut i = 0usize;
        while i < bytes.len() {
            let at_boundary = i == 0
                || !out[..i]
                    .chars()
                    .next_back()
                    .is_some_and(|c| c.is_ascii_alphanumeric());
            if at_boundary
                && i + 4 <= bytes.len()
                && bytes[i..i + 4].eq_ignore_ascii_case(b"www.")
            {
                rebuilt.push_str(&out[i..i + 3]);
                rebuilt.push('\u{FF0E}');
                i += 4;
            } else if let Some(ch) = out[i..].chars().next() {
                rebuilt.push(ch);
                i += ch.len_utf8();
            } else {
                break;
            }
        }
        out = rebuilt;
        out
    };
    fn escape_markdown_metachars(s: &str) -> String => {
        let mut out = String::with_capacity(s.len() + 8);
        for ch in s.chars() {
            if matches!(ch, '\\' | '[' | ']' | '(' | ')' | '*' | '_' | '~' | '`' | '<' | '>' | '|' | '$' | '#' | '!') {
                out.push('\\');
            }
            out.push(ch);
        }
        out
    };
    fn neutralize_broadcast_leading_char(s: &str) -> Option<String> => {
        const BROADCAST_ALL_ZH: &str = "\u{6240}\u{6709}\u{4EBA}";
        if s.starts_with(BROADCAST_ALL_ZH) {
            return Some(format!("\u{00B7}{s}"));
        }
        let mut chars = s.chars();
        if let Some(first) = chars.next()
            && first.is_ascii_alphabetic()
            && let Some(fw) = char::from_u32(first as u32 + 0xFEE0)
        {
            let mut neutralized = String::with_capacity(s.len() + 3);
            neutralized.push(fw);
            neutralized.push_str(chars.as_str());
            return Some(neutralized);
        }
        None
    };
    fn neutralize_broadcast_mention_prefix(s: &str) -> Option<String> => {
        let _kw = matches_broadcast_mention_prefix(s)?;
        neutralize_broadcast_leading_char(s)
    };
    pub(crate) fn sanitize_mention_label(raw: &str) -> String => {
        let mut out = String::with_capacity(raw.len());
        let mut prev_space = false;
        for ch in raw.chars() {
            if matches!(ch, '\r' | '\n' | '\t') {
                if !prev_space && !out.is_empty() {
                    out.push(' ');
                    prev_space = true;
                }
            } else if ch.is_control()
                || oarchat_markdown::is_csv_ignorable_unicode_char(ch)
                || ch == '\u{FFFD}'
            {
                continue;
            } else if ch == '|' {
                // Replace WYSIWYG extension metacharacters with fullwidth lookalikes rather than
                // deleting them, so mode round-trips can never resurrect `||spoiler||`,
                // `<details>/<summary>`, or `$math$` markup (F-e1e83199c4) AND names like `a|ll`
                // cannot collapse into a broadcast keyword.
                out.push('\u{FF5C}');
                prev_space = false;
            } else if ch == '<' {
                out.push('\u{FF1C}');
                prev_space = false;
            } else if ch == '>' {
                out.push('\u{FF1E}');
                prev_space = false;
            } else if ch == '$' {
                out.push('\u{FF04}');
                prev_space = false;
            } else if ch == '@' {
                // Prevent remote display names from smuggling `@all` / `@everyone` broadcast mentions (M3).
                out.push('\u{FF20}');
                prev_space = false;
            } else if ch == '&' {
                // Neutralize HTML named/numeric character references (e.g. `&commat;all`,
                // `&#64;all`, `&lt;details&gt;`) so Markdown/HTML entity decoding on
                // source-to-rich round-trip can never recreate `@all` or active markup (X-6231267110).
                out.push('\u{FF06}');
                prev_space = false;
            } else {
                out.push(ch);
                prev_space = ch.is_whitespace();
            }
        }
        let clean_owned = neutralize_mention_urls(out.trim());
        let clean = clean_owned.as_str();
        // Prevent sanitized display names (e.g. `all|`, `a\u{200B}ll`, `everyone$`) from folding
        // into broadcast mentions (`@all` / `@everyone` / localized broadcast token) when the
        // sanitized text no longer equals the member's raw display name (which otherwise fails
        // exact member lookup on the server and falls through to a channel-wide broadcast).
        if clean != raw.trim()
            && let Some(neutralized) = neutralize_broadcast_mention_prefix(clean)
        {
            return neutralized;
        }
        clean_owned
    };
    /// Sanitizes a remote display name for WYSIWYG rich-editor insertion where
    /// `serialize_doc_to_markdown` subsequently runs `MarkdownFormat::serialize` (which
    /// backslash-escapes `*`, `[`, `~`, `\`, `_`, etc.) and `unescape_wysiwyg_extensions`
    /// (M3, M8, X-6231267110, F-e1e83199c4).
    pub(crate) fn sanitize_wysiwyg_mention_label(raw: &str) -> String => {
        let clean = sanitize_mention_label(raw);
        let md_escaped = escape_markdown_metachars(&clean);
        // If `MarkdownFormat::serialize` will backslash-escape characters in `clean` AND the
        // escaped form starts with a broadcast token (e.g. `all*` -> `all\*`, `all[` -> `all\[`,
        // `all~` -> `all\~`, `all\` -> `all\\`, `all_ops` -> `all\_ops`, `all (dev)` -> `all \(dev\)`,
        // `\u{6240}\u{6709}\u{4EBA}*` -> `\u{6240}\u{6709}\u{4EBA}\*`), neutralize the leading
        // character up front so serialized markdown can NEVER resolve as a channel-wide broadcast.
        if md_escaped != raw.trim()
            && matches_broadcast_mention_prefix(&md_escaped).is_some()
            && let Some(neutralized) = neutralize_broadcast_leading_char(&clean)
        {
            return neutralized;
        }
        clean
    };
    pub(crate) fn escape_markdown_mention_label(raw: &str) -> String => {
        let clean = sanitize_mention_label(raw);
        let out = escape_markdown_metachars(&clean);
        // X-6231267110 / F-e1e83199c4: Backslash-escaping punctuation immediately after a
        // broadcast word (e.g. `all!` -> `all\!`, `all*` -> `all\*`, `all_ops` -> `all\_ops`,
        // `all (dev)` -> `all \(dev\)`, `\u{6240}\u{6709}\u{4EBA}!` -> `\u{6240}\u{6709}\u{4EBA}\!`)
        // alters the token so it no longer matches the raw display name on the server while
        // terminating the broadcast prefix with `\` or space. Neutralize the prefix so it can
        // never resolve as a channel-wide broadcast.
        if out != raw.trim()
            && let Some(neutralized) = neutralize_broadcast_mention_prefix(&out)
        {
            return neutralized;
        }
        out
    };
    /// Whole-document markdown escaper used as the WYSIWYG serializer fallback.
    /// Unlike [`escape_markdown_mention_label`] it preserves newlines, `@`
    /// mentions and surrounding whitespace; it only backslash-escapes markdown
    /// metacharacters so plain text cannot turn into syntax.
    pub(crate) fn escape_markdown_plain_text(raw: &str) -> String => {
        let mut out = String::with_capacity(raw.len() + 8);
        for ch in raw.chars() {
            if matches!(ch, '\\' | '[' | ']' | '(' | ')' | '*' | '_' | '~' | '`' | '<' | '>' | '|' | '$' | '#' | '!') {
                out.push('\\');
            }
            out.push(ch);
        }
        out
    };
    pub(crate) fn mention_token_variants(display_name: &str) -> Vec<String> => {
        let raw = format!("@{display_name}");
        let esc = format!("@{}", escape_markdown_mention_label(display_name));
        let clean = format!("@{}", sanitize_mention_label(display_name));
        let wysiwyg_label = sanitize_wysiwyg_mention_label(display_name);
        let wysiwyg = format!("@{wysiwyg_label}");
        let wysiwyg_esc = format!("@{}", escape_markdown_mention_label(&wysiwyg_label));
        // Compatibility for pre-existing persisted drafts created when `|<>$` were stripped
        // instead of mapped to fullwidth lookalikes (never admitting folded broadcast keywords).
        let legacy_stripped_label: String = display_name
            .chars()
            .filter(|c| {
                !c.is_control()
                    && !oarchat_markdown::is_csv_ignorable_unicode_char(*c)
                    && *c != '\u{FFFD}'
                    && !matches!(*c, '|' | '<' | '>' | '$')
            })
            .map(|c| match c {
                '@' => '\u{FF20}',
                '&' => '\u{FF06}',
                other => other,
            })
            .collect::<String>()
            .trim()
            .to_string();
        let legacy_tok = (legacy_stripped_label != display_name.trim()
            && !legacy_stripped_label.is_empty()
            && matches_broadcast_mention_prefix(&legacy_stripped_label).is_none())
        .then(|| format!("@{legacy_stripped_label}"));
        let mut out = Vec::with_capacity(6);
        for tok in [esc, wysiwyg_esc, raw, clean, wysiwyg]
            .into_iter()
            .chain(legacy_tok)
        {
            if tok.len() > 1 && !out.contains(&tok) {
                out.push(tok);
            }
        }
        out.sort_by_key(|a| std::cmp::Reverse(a.len()));
        out
    };
    pub(crate) fn matched_mention_len_u16_at(text: &str, s_u16: usize, display_name: &str) -> Option<usize> => {
        let is_cont = |c: char| c.is_alphanumeric() || c == '_';
        let b = utf16_to_byte_offset(text, s_u16);
        let prev_ok = text
            .get(..b)
            .and_then(|before| before.chars().next_back())
            .is_none_or(|c| !is_cont(c) && c != '.');
        if !prev_ok {
            return None;
        }
        let rest = text.get(b..)?;
        for token in mention_token_variants(display_name) {
            if rest.starts_with(token.as_str())
                && rest[token.len()..]
                    .chars()
                    .next()
                    .is_none_or(|c| !is_cont(c))
            {
                return Some(token.encode_utf16().count());
            }
        }
        None
    };
    pub(crate) fn is_valid_mention_at(text: &str, s_u16: usize, display_name: &str) -> bool => {
        matched_mention_len_u16_at(text, s_u16, display_name).is_some()
    };
    pub(crate) fn reconcile_draft_mentions_for_edit(old: &str, new: &str, mentions: &mut Vec<DraftMention>) => {
        if mentions.is_empty() || old == new {
            return;
        }
        let old_u16: Vec<u16> = old.encode_utf16().collect();
        let new_u16: Vec<u16> = new.encode_utf16().collect();
        let mut pref = 0usize;
        let max_pref = old_u16.len().min(new_u16.len());
        while pref < max_pref && old_u16[pref] == new_u16[pref] {
            pref += 1;
        }
        let mut suf = 0usize;
        let max_suf = (old_u16.len() - pref).min(new_u16.len() - pref);
        while suf < max_suf && old_u16[old_u16.len() - 1 - suf] == new_u16[new_u16.len() - 1 - suf] {
            suf += 1;
        }
        let old_edit_start = pref;
        let old_edit_end = old_u16.len() - suf;
        let new_edit_end = new_u16.len() - suf;
        let delta = new_edit_end as isize - old_edit_end as isize;
        let mut claimed: Vec<(usize, usize)> = Vec::with_capacity(mentions.len());
        let mut updated: Vec<DraftMention> = Vec::with_capacity(mentions.len());
        for mut m in mentions.drain(..) {
            let ms_s = m.start.0 as usize;
            let ms_l = m.length.0 as usize;
            let ms_e = ms_s.saturating_add(ms_l);
            let candidate = if ms_e <= old_edit_start {
                matched_mention_len_u16_at(new, ms_s, &m.display_name).map(|l| (ms_s, l))
            } else if ms_s >= old_edit_end {
                let shifted = (ms_s as isize + delta).max(0) as usize;
                matched_mention_len_u16_at(new, shifted, &m.display_name).map(|l| (shifted, l))
            } else {
                // Inside edited span (e.g., wrapped in **bold** or escaped by WYSIWYG serializer):
                // re-anchor across all valid mention token variants (`raw`/`escaped`/`sanitized`/`wysiwyg`).
                let target = (ms_s as isize + delta).max(0) as usize;
                mention_token_variants(&m.display_name)
                    .into_iter()
                    .flat_map(|token| {
                        new.match_indices(&token)
                            .map(|(b_pos, _)| new[..b_pos].encode_utf16().count())
                            .collect::<Vec<_>>()
                    })
                    .filter_map(|u16_pos| {
                        let len_u16 = matched_mention_len_u16_at(new, u16_pos, &m.display_name)?;
                        let end_u16 = u16_pos + len_u16;
                        (!claimed.iter().any(|&(cs, ce)| u16_pos < ce && end_u16 > cs))
                            .then_some((u16_pos, len_u16))
                    })
                    .min_by_key(|&(u16_pos, _)| u16_pos.abs_diff(target))
            };
            if let Some((pos, len_u16)) = candidate
                && !claimed.iter().any(|&(cs, ce)| pos < ce && pos + len_u16 > cs)
            {
                m.start = Utf16Offset(pos as u32);
                m.length = Utf16Offset(len_u16 as u32);
                claimed.push((pos, pos + len_u16));
                updated.push(m);
            }
        }
        updated.sort_by_key(|m| m.start.0);
        *mentions = updated;
    };
    pub(crate) fn apply_source_draft_update(
        store: ClientStore,
        next: String,
        next_sel: Option<(usize, usize)>,
    ) => {
        let prev = store.composer_draft.get_untracked();
        if prev != next && !store.composer_mentions.with_untracked(Vec::is_empty) {
            store.composer_mentions.update(|ms| {
                reconcile_draft_mentions_for_edit(&prev, &next, ms);
            });
        }
        if store.editing_message_id.get_untracked().is_none() {
            store.draft_dirty.replace(true);
        }
        batch(|| {
            if prev != next {
                store.composer_draft.set(next);
            }
            if let Some(sel) = next_sel && store.composer_selection.get_untracked() != sel {
                store.composer_selection.set(sel);
            }
        });
    };
    pub(crate) fn prepare_source_url_wrap_paste(
        cur_draft: &str,
        sel: (usize, usize),
        pasted_text: &str,
    ) -> Option<PendingSourcePaste> => {
        let (sr, er) = (sel.0.min(sel.1), sel.0.max(sel.1));
        if sr >= er {
            return None;
        }
        let trimmed = pasted_text.trim();
        let looks_like_url = trimmed.len() >= 7
            && !trimmed.chars().any(char::is_whitespace)
            && (trimmed.get(..8).is_some_and(|p| p.eq_ignore_ascii_case("https://"))
                || trimmed.get(..7).is_some_and(|p| p.eq_ignore_ascii_case("http://"))
                || trimmed.get(..4).is_some_and(|p| p.eq_ignore_ascii_case("www.")));
        if !looks_like_url {
            return None;
        }
        let href = crate::link_preview::normalize_user_link_input(trimmed)?;
        let st = utf16_to_byte_offset(cur_draft, sr);
        let en = utf16_to_byte_offset(cur_draft, er);
        if st >= en || en > cur_draft.len() {
            return None;
        }
        let sel_txt = &cur_draft[st..en];
        if sel_txt.trim().is_empty() || sel_txt.contains('\n') || sel_txt.trim() == href {
            return None;
        }
        Some(PendingSourcePaste {
            start_u16: sr,
            raw_pasted: pasted_text.to_string(),
            replacement: format!("[{sel_txt}]({href})"),
        })
    };
    pub(crate) fn prepare_source_table_paste(
        sel: (usize, usize),
        pasted_text: &str,
    ) -> Option<PendingSourcePaste> => {
        let md_tbl = oarchat_markdown::tsv_or_csv_to_markdown_table(pasted_text)?;
        Some(PendingSourcePaste {
            start_u16: sel.0.min(sel.1),
            raw_pasted: pasted_text.to_string(),
            replacement: md_tbl,
        })
    };
    pub(crate) fn apply_pending_source_paste(
        v: &str,
        pending: PendingSourcePaste,
    ) -> (String, Option<(usize, usize)>) => {
        let p_norm = pending.raw_pasted.replace("\r\n", "\n").replace('\r', "\n");
        let mut raw_start_b = utf16_to_byte_offset(v, pending.start_u16).min(v.len());
        if raw_start_b > 0
            && v.as_bytes()[raw_start_b - 1] == b'\r'
            && v.as_bytes().get(raw_start_b) == Some(&b'\n')
        {
            raw_start_b += 1;
        }
        let prefix_norm = v[..raw_start_b].replace("\r\n", "\n").replace('\r', "\n");
        let suffix_norm = v[raw_start_b..].replace("\r\n", "\n").replace('\r', "\n");
        let matched_len = if suffix_norm.starts_with(&p_norm) {
            Some(p_norm.len())
        } else {
            let p_trim = p_norm.trim();
            if !p_trim.is_empty() && suffix_norm.starts_with(p_trim) {
                Some(p_trim.len())
            } else {
                None
            }
        };
        if let Some(mlen) = matched_len {
            let next = format!("{prefix_norm}{}{}", pending.replacement, &suffix_norm[mlen..]);
            let new_caret =
                prefix_norm.encode_utf16().count() + pending.replacement.encode_utf16().count();
            (next, Some((new_caret, new_caret)))
        } else {
            (v.to_string(), None)
        }
    };
    pub fn apply_composer_block(store: ClientStore, kind: ComposerBlockKind) => {
        if store.dispatch_composer_editor_action(ComposerEditorAction::InsertBlock(kind)) { return; }
        let cur = store.composer_draft.get();
        let base = if cur.trim() == "/" { String::new() } else { cur };
        let sel = if base.is_empty() { (0, 0) } else { store.composer_selection.get() };
        let next = apply_block_format(&base, sel, kind);
        let c16 = next.encode_utf16().count();
        apply_source_draft_update(store, next, Some((c16, c16)));
    };
    fn fmt_icon(mode: MarkdownMode) -> I => match mode {
        MarkdownMode::Bold => I::Bold, MarkdownMode::Italic => I::Italic,
        MarkdownMode::Strike => I::Strikethrough, MarkdownMode::Heading => I::Heading,
        MarkdownMode::Link => I::Link, MarkdownMode::Code => I::Code,
        MarkdownMode::Quote => I::Quote, MarkdownMode::Ul => I::ListBulleted, MarkdownMode::Ol => I::ListNumbered,
    };
    pub fn apply_composer_markdown_mode(store: ClientStore, mode: MarkdownMode) => {
        if mode == MarkdownMode::Link { open_insert_link_dialog(store); return; }
        if store.dispatch_composer_editor_action(ComposerEditorAction::ToggleMode(mode)) { return; }
        let (cur, mut sel) = (store.composer_draft.get(), store.composer_selection.get());
        if sel == (0, 0) && !cur.is_empty() && matches!(mode, MarkdownMode::Bold | MarkdownMode::Italic | MarkdownMode::Strike | MarkdownMode::Code) {
            let e = cur.encode_utf16().count();
            sel = (e, e);
        }
        let r = apply_markdown(&cur, sel.0, sel.1, mode);
        apply_source_draft_update(store, r.message, Some((r.sel_start_u16, r.sel_end_u16)));
    };
    pub fn contains_broadcast_mention(text: &str) -> bool => {
        let (zh, en) = (oarchat_i18n::t(oarchat_i18n::Locale::ZhCn, "mentionAllLabel"), oarchat_i18n::t(oarchat_i18n::Locale::En, "mentionAllLabel"));
        text.match_indices('@').any(|(i, _)| {
            (i == 0 || text[..i].chars().next_back().is_none_or(|p| p.is_whitespace() || matches!(p, '(' | '[' | ',' | '\u{FF0C}'))) && {
                let tok: String = text[i + 1..].chars().take_while(|c| !c.is_whitespace() && !matches!(c, ',' | '.' | ':' | ';' | '!' | '?' | ')' | ']' | '\u{FF0C}' | '\u{3002}')).collect();
                ["all", "everyone", "channel", en].iter().any(|a| tok.eq_ignore_ascii_case(a)) || tok == zh
            }
        })
    };
    pub fn active_mention_query(draft: &str) -> Option<(usize, String)> => {
        let at = draft.rfind('@')?;
        if at > 0 {
            let prev = draft[..at].chars().next_back()?;
            if !prev.is_whitespace() && !matches!(prev, '(' | '[' | ',' | '\u{FF0C}' | '\u{3001}' | '\u{FFFC}') {
                return None;
            }
        }
        let q = &draft[at + 1..];
        (!q.chars().any(|c| c.is_whitespace() || c == '\u{FFFC}')).then(|| (at, q.to_lowercase()))
    };
    pub fn active_mention_query_at_caret(draft: &str, sel: (usize, usize)) -> Option<(usize, usize, String)> => {
        if sel.0 != sel.1 {
            return None;
        }
        let caret_b = utf16_to_byte_offset(draft, sel.1).min(draft.len());
        let (at_b, q) = active_mention_query(&draft[..caret_b])?;
        Some((at_b, caret_b, q))
    };
    pub fn insert_mention_trigger(store: ClientStore) => {
        if store.dispatch_composer_editor_action(ComposerEditorAction::InsertMentionTrigger) { return; }
        let cur = store.composer_draft.get_untracked();
        let sel = store.composer_selection.get_untracked();
        let (s_u16, e_u16) = (sel.0.min(sel.1), sel.0.max(sel.1));
        let sb = utf16_to_byte_offset(&cur, s_u16).min(cur.len());
        let eb = utf16_to_byte_offset(&cur, e_u16).min(cur.len());
        if s_u16 == e_u16
            && let Some((at, caret_b, q)) = active_mention_query_at_caret(&cur, sel)
            && q.is_empty()
            && at + 1 == caret_b
        {
            let next = format!("{}{}", &cur[..at], &cur[caret_b..]);
            let at_u16 = cur[..at].encode_utf16().count();
            shift_draft_mentions(store, at_u16, s_u16, -1);
            if store.editing_message_id.get_untracked().is_none() {
                store.draft_dirty.replace(true);
            }
            batch(|| {
                store.composer_draft.set(next);
                store.composer_selection.set((at_u16, at_u16));
            });
            return;
        }
        let (before, after) = (&cur[..sb], &cur[eb..]);
        let sp = before
            .chars()
            .next_back()
            .is_some_and(|c| !c.is_whitespace() && !matches!(c, '(' | '[' | ',' | '\u{FF0C}'));
        let ins = if sp { " @" } else { "@" };
        let next = format!("{before}{ins}{after}");
        let new_caret = s_u16 + ins.encode_utf16().count();
        let delta = ins.encode_utf16().count() as isize - (e_u16 - s_u16) as isize;
        shift_draft_mentions(store, s_u16, e_u16, delta);
        if store.editing_message_id.get_untracked().is_none() {
            store.draft_dirty.replace(true);
        }
        batch(|| {
            store.composer_draft.set(next);
            store.composer_selection.set((new_caret, new_caret));
        });
    };
    fn picked_files_to_candidates(
        picked: Vec<nsh_core::picker::PickedFile>,
        max_upload_bytes: u64,
    ) -> Vec<crate::live_api_ext::PendingUploadCandidate> => {
        use crate::live_api_ext::PendingUploadCandidate as Cand;
        picked.into_iter().map(|f| match f.status {
            nsh_core::picker::PickedStatus::TooLarge => Cand::TooLarge {
                name: f.name,
                size_bytes: (f.len > 0).then_some(f.len),
                limit_bytes: max_upload_bytes,
            },
            nsh_core::picker::PickedStatus::Read => {
                let raw_slice = f.data.bytes();
                let byte_len = f.len.max(raw_slice.len() as u64);
                if raw_slice.is_empty() {
                    Cand::Empty { name: f.name }
                } else if byte_len > max_upload_bytes {
                    Cand::TooLarge {
                        name: f.name,
                        size_bytes: Some(byte_len),
                        limit_bytes: max_upload_bytes,
                    }
                } else {
                    Cand::Valid { name: f.name, mime: f.mime, bytes: raw_slice.to_vec() }
                }
            }
            _ => Cand::Empty { name: f.name },
        }).collect()
    };
    #[cfg(all(test, not(target_arch = "wasm32")))]
    pub(crate) fn pasted_files_to_candidates(files: &[PastedAttachmentInput<'_>]) -> Vec<crate::live_api_ext::PendingUploadCandidate> => {
        pasted_files_to_candidates_with_limit(files, crate::state::MAX_UPLOAD_BYTES)
    };
    pub(crate) fn pasted_files_to_candidates_with_limit(
        files: &[PastedAttachmentInput<'_>],
        max_upload_bytes: u64,
    ) -> Vec<crate::live_api_ext::PendingUploadCandidate> => {
        use crate::live_api_ext::PendingUploadCandidate as Cand;
        files.iter().map(|f| {
            let mime = crate::media::normalize_upload_mime(f.mime, f.name, f.data);
            let name = if f.name.trim().is_empty() {
                let ext = crate::media::extension_for_mime(&mime).unwrap_or("bin");
                format!("paste.{ext}")
            } else {
                f.name.to_string()
            };
            if f.data.is_empty() {
                Cand::Empty { name }
            } else if f.data.len() as u64 > max_upload_bytes {
                Cand::TooLarge {
                    name,
                    size_bytes: Some(f.data.len() as u64),
                    limit_bytes: max_upload_bytes,
                }
            } else {
                Cand::Valid { name, mime, bytes: f.data.to_vec() }
            }
        }).collect()
    };
    #[cfg(all(test, not(target_arch = "wasm32")))]
    pub(crate) fn handle_pasted_attachments_for_scope(
        store: ClientStore,
        scope: ComposerScope,
        files: &[PastedAttachmentInput<'_>],
        uris: &[String],
        has_too_large: bool,
    ) => {
        let too_large = if has_too_large {
            vec![(String::new(), None)]
        } else {
            Vec::new()
        };
        handle_pasted_attachments_with_too_large(store, scope, files, uris, &too_large);
    };
    pub(crate) fn handle_pasted_attachments_with_too_large(
        store: ClientStore,
        scope: ComposerScope,
        files: &[PastedAttachmentInput<'_>],
        uris: &[String],
        too_large: &[(String, Option<u64>)],
    ) => {
        let in_edit_mode = match scope {
            ComposerScope::Main => store.editing_message_id.get_untracked().is_some(),
            ComposerScope::Thread => store.thread_editing_message_id.get_untracked().is_some(),
        };
        if in_edit_mode {
            return;
        }
        if files.is_empty() && uris.is_empty() && too_large.is_empty() {
            return;
        }
        let max_bytes = store.effective_max_upload_bytes_untracked();
        if !store.is_live_connected_untracked() {
            if !too_large.is_empty() {
                let rejected: Vec<crate::state::RejectedUploadFile> = too_large
                    .iter()
                    .map(|(nm, sz)| crate::state::RejectedUploadFile {
                        name: nm.clone(),
                        size_bytes: *sz,
                        reason: crate::state::UploadQuotaBlockReason::SingleFileLimitExceeded,
                    })
                    .collect();
                store.present_upload_quota_blocked(
                    crate::state::UploadQuotaSource::ChatAttachment,
                    crate::state::UploadQuotaBlockReason::SingleFileLimitExceeded,
                    rejected,
                    0,
                    max_bytes,
                    None,
                );
            } else {
                store.show_toast(store.tr("toastCannotUploadOffline"), OpsToastTone::Warning);
            }
            return;
        }
        let Some(target) = crate::live_api_ext::AttachmentUploadTarget::capture_for_scope(store, scope) else { return };
        if !files.is_empty() || !too_large.is_empty() {
            let all_stageable_media = !files.is_empty()
                && files.iter().all(|f| {
                    let norm = crate::media::normalize_upload_mime(f.mime, f.name, f.data);
                    crate::media_staging::is_stageable_media_item(f.name, &norm)
                });
            if all_stageable_media {
                let mut native_items: Vec<oarchat_nshm::NativePickedMedia> = files
                    .iter()
                    .map(|f| {
                        let mime = crate::media::normalize_upload_mime(f.mime, f.name, f.data);
                        let name = if f.name.trim().is_empty() {
                            let ext = crate::media::extension_for_mime(&mime).unwrap_or("png");
                            format!("paste.{ext}")
                        } else {
                            f.name.to_string()
                        };
                        oarchat_nshm::NativePickedMedia::Read {
                            name,
                            mime,
                            bytes: f.data.to_vec(),
                        }
                    })
                    .collect();
                for (nm, sz) in too_large {
                    native_items.push(oarchat_nshm::NativePickedMedia::TooLarge {
                        name: nm.clone(),
                        size: sz.unwrap_or(0),
                    });
                }
                let append_sid =
                    crate::media_staging::matching_append_session_id(store, target);
                crate::media_staging::ingest_native_picked_into_staging(
                    store,
                    target,
                    max_bytes,
                    append_sid,
                    native_items,
                );
                return;
            }
            let mut cands = pasted_files_to_candidates_with_limit(files, max_bytes);
            for (nm, sz) in too_large {
                cands.push(crate::live_api_ext::PendingUploadCandidate::TooLarge {
                    name: nm.clone(),
                    size_bytes: *sz,
                    limit_bytes: max_bytes,
                });
            }
            crate::live_api_ext::ingest_composer_upload_candidates(store, target, cands);
            return;
        }
        #[cfg(not(target_arch = "wasm32"))]
        if !uris.is_empty() {
            let pairs: Vec<(String, String)> = uris.iter().map(|u| (u.clone(), String::new())).collect();
            ingest_local_file_uris(store, scope, &pairs);
        }
    };
    pub(crate) fn check_workspace_upload_preconditions(store: ClientStore) -> Option<u64> => {
        let max_bytes = store.effective_max_upload_bytes_untracked();
        if let Some(q) = store.workspace_storage_quota_snapshot_untracked() {
            if q.is_frozen {
                store.present_upload_quota_blocked(
                    crate::state::UploadQuotaSource::ChatAttachment,
                    crate::state::UploadQuotaBlockReason::WorkspaceFrozen,
                    Vec::new(),
                    0,
                    max_bytes,
                    None,
                );
                return None;
            }
            if q.quota_bytes > 0 && q.remaining_bytes == 0 {
                store.present_upload_quota_blocked(
                    crate::state::UploadQuotaSource::ChatAttachment,
                    crate::state::UploadQuotaBlockReason::WorkspaceStorageExceeded,
                    Vec::new(),
                    0,
                    max_bytes,
                    None,
                );
                return None;
            }
        }
        Some(max_bytes)
    };
    pub fn trigger_composer_pick_files_for_scope(store: ClientStore, scope: ComposerScope) => {
        let in_edit_mode = match scope {
            ComposerScope::Main => store.editing_message_id.get_untracked().is_some(),
            ComposerScope::Thread => store.thread_editing_message_id.get_untracked().is_some(),
        };
        if in_edit_mode {
            return;
        }
        if !store.is_live_connected_untracked() {
            store.show_toast(store.tr("toastCannotUploadOffline"), OpsToastTone::Warning);
            return;
        }
        let Some(max_bytes) = check_workspace_upload_preconditions(store) else { return };
        let remaining = store.remaining_attachment_slots_untracked(scope);
        if remaining == 0 {
            let max_s = MAX_ATTACHMENTS_PER_MSG.to_string();
            store.show_toast(store.tr_args("composerMaxAttachmentsError", &[("count", &max_s)]), OpsToastTone::Error);
            return;
        }
        let Some(target) = crate::live_api_ext::AttachmentUploadTarget::capture_for_scope(store, scope) else { return };
        let Some(picker_guard) = store.try_acquire_native_picker_guard() else {
            return;
        };
        dismiss_keyboard();
        // Dispatch pick synchronously inside the click handler so browser user activation is preserved.
        let req = nsh_core::picker::FilePickRequest::new(true, remaining as u32)
            .max_size(max_bytes);
        let pick_handle = crate::media_staging::GuardedFilePick::start(req);
        crate::live_api::spawn_app(async move {
            let picked = pick_handle.finish().await;
            drop(picker_guard);
            let in_edit_now = match scope {
                ComposerScope::Main => store.editing_message_id.get_untracked().is_some(),
                ComposerScope::Thread => store.thread_editing_message_id.get_untracked().is_some(),
            };
            if in_edit_now || !target.matches_store(store) || picked.is_empty() { return; }
            let cands = picked_files_to_candidates_offloaded(picked, max_bytes).await;
            let in_edit_now = match scope {
                ComposerScope::Main => store.editing_message_id.get_untracked().is_some(),
                ComposerScope::Thread => store.thread_editing_message_id.get_untracked().is_some(),
            };
            if in_edit_now || !target.matches_store(store) || cands.is_empty() { return; }
            crate::live_api_ext::ingest_composer_upload_candidates(
                store,
                target,
                cands,
            );
        });
    };
    pub fn trigger_composer_pick_media_for_scope(store: ClientStore, scope: ComposerScope) => {
        let in_edit_mode = match scope {
            ComposerScope::Main => store.editing_message_id.get_untracked().is_some(),
            ComposerScope::Thread => store.thread_editing_message_id.get_untracked().is_some(),
        };
        if in_edit_mode {
            return;
        }
        if !store.is_live_connected_untracked() {
            store.show_toast(store.tr("toastCannotUploadOffline"), OpsToastTone::Warning);
            return;
        }
        let Some(max_bytes) = check_workspace_upload_preconditions(store) else { return };
        let remaining = store.remaining_attachment_slots_untracked(scope);
        if remaining == 0 {
            let max_s = MAX_ATTACHMENTS_PER_MSG.to_string();
            store.show_toast(store.tr_args("composerMaxAttachmentsError", &[("count", &max_s)]), OpsToastTone::Error);
            return;
        }
        let Some(target) = crate::live_api_ext::AttachmentUploadTarget::capture_for_scope(store, scope) else { return };
        let filter_label = store.tr("photosAndVideos");
        let append_sid = crate::media_staging::matching_append_session_id(store, target);
        // On iOS (`PHPickerViewController`) and Android (`MediaStore.ACTION_PICK_IMAGES`),
        // launch the zero-permission native combined Photos & Videos picker and route items
        // straight into the inline composer attachment tray (zero blocking modal).
        if crate::media_staging::trigger_native_mobile_media_picker(
            store,
            scope,
            target,
            remaining,
            max_bytes,
            append_sid,
        ) {
            return;
        }
        let Some(picker_guard) = store.try_acquire_native_picker_guard() else {
            return;
        };
        dismiss_keyboard();
        // Desktop & Web: dispatch pick synchronously inside the click handler to preserve
        // browser user activation, then route straight into the inline composer attachment tray.
        let req = nsh_core::picker::FilePickRequest::new(true, remaining as u32)
            .max_size(max_bytes)
            .filter(FileFilter::new(filter_label, MEDIA_PICK_EXTS.iter().copied()));
        let pick_handle = crate::media_staging::GuardedFilePick::start(req);
        crate::live_api::spawn_app(async move {
            let picked = pick_handle.finish().await;
            drop(picker_guard);
            let in_edit_now = match scope {
                ComposerScope::Main => store.editing_message_id.get_untracked().is_some(),
                ComposerScope::Thread => store.thread_editing_message_id.get_untracked().is_some(),
            };
            if in_edit_now || !target.matches_store(store) || picked.is_empty() { return; }
            let cur_append_sid = crate::media_staging::matching_append_session_id(store, target);
            crate::media_staging::ingest_picked_files_into_staging(
                store,
                target,
                max_bytes,
                cur_append_sid,
                picked,
            );
        });
    };
    pub fn trigger_composer_pick_files(store: ClientStore) => {
        trigger_composer_pick_files_for_scope(store, ComposerScope::Main);
    };
    pub fn trigger_composer_pick_images(store: ClientStore) => {
        trigger_composer_pick_media_for_scope(store, ComposerScope::Main);
    };
    #[allow(dead_code)]
    pub(crate) fn collect_mention_choices(store: ClientStore, query: &str) -> Vec<MentionChoice> => {
        crate::mention_picker::collect_mention_results(store, query, false).choices_only()
    };
    pub(crate) fn apply_mention_choices(store: ClientStore, choices: &[MentionChoice]) => {
        if choices.is_empty() { return; }
        if choices.len() == 1 {
            apply_mention_choice(store, &choices[0]);
            return;
        }
        store.trigger_haptic(nsh_core::Haptic::Selection);
        let items: Vec<(String, Option<(Uuid, String)>)> = choices
            .iter()
            .map(|ch| match ch {
                MentionChoice::BroadcastAll { label, .. } => (label.clone(), None),
                MentionChoice::Member { id, display_name, .. } => (display_name.clone(), Some((*id, display_name.clone()))),
            })
            .collect();
        if store.dispatch_composer_editor_action(ComposerEditorAction::ApplyMentions(items)) {
            return;
        }
        for ch in choices {
            apply_mention_choice(store, ch);
        }
    };
    pub(crate) fn apply_mention_choice(store: ClientStore, choice: &MentionChoice) => {
        store.trigger_haptic(nsh_core::Haptic::Selection);
        let (label, member) = match choice {
            MentionChoice::BroadcastAll { label, .. } => (label.clone(), None),
            MentionChoice::Member { id, display_name, .. } => (display_name.clone(), Some((*id, display_name.clone()))),
        };
        if store.dispatch_composer_editor_action(ComposerEditorAction::ApplyMention { label, member }) { return; }
        let cur = store.composer_draft.get_untracked();
        let sel = store.composer_selection.get_untracked();
        let raw_token = match choice {
            MentionChoice::BroadcastAll { label, .. } => format!("@{}", escape_markdown_mention_label(label)),
            MentionChoice::Member { display_name, .. } => format!("@{}", escape_markdown_mention_label(display_name)),
        };
        let (rep_start_b, rep_end_b, leading_sp) = if let Some((at, caret_b, _)) = active_mention_query_at_caret(&cur, sel) {
            (at, caret_b, false)
        } else {
            let (s_u16, e_u16) = (sel.0.min(sel.1), sel.0.max(sel.1));
            let sb = utf16_to_byte_offset(&cur, s_u16).min(cur.len());
            let eb = utf16_to_byte_offset(&cur, e_u16).min(cur.len());
            let sp = cur[..sb].chars().next_back().is_some_and(|c| !c.is_whitespace() && !matches!(c, '(' | '[' | ',' | '\u{FF0C}'));
            (sb, eb, sp)
        };
        let (pfx, after) = (&cur[..rep_start_b], &cur[rep_end_b..]);
        let needs_sp = !after.starts_with(' ');
        let pfx_u16 = pfx.encode_utf16().count();
        let old_end_u16 = cur[..rep_end_b].encode_utf16().count();
        let lead = if leading_sp { " " } else { "" };
        let inserted = if needs_sp { format!("{lead}{raw_token} ") } else { format!("{lead}{raw_token}") };
        let ins_u16 = inserted.encode_utf16().count();
        let token_start_u16 = pfx_u16 + usize::from(leading_sp);
        let new_caret = pfx_u16 + ins_u16 + usize::from(!needs_sp);
        let delta = ins_u16 as isize - (old_end_u16 - pfx_u16) as isize;
        let next = format!("{pfx}{inserted}{after}");
        shift_draft_mentions(store, pfx_u16, old_end_u16, delta);
        if store.editing_message_id.get_untracked().is_none() {
            store.draft_dirty.replace(true);
        }
        batch(|| {
            store.composer_draft.set(next);
            store.composer_selection.set((new_caret, new_caret));
            if let MentionChoice::Member { id, display_name, .. } = choice {
                let l16 = raw_token.encode_utf16().count() as u32;
                store.composer_mentions.update(|ms| {
                    ms.push(DraftMention {
                        user_id: *id,
                        display_name: display_name.clone(),
                        start: Utf16Offset(token_start_u16 as u32),
                        length: Utf16Offset(l16),
                    });
                    ms.sort_by_key(|m| m.start.0);
                });
            }
        });
    };
    pub(crate) fn open_insert_link_dialog(store: ClientStore) => {
        let sr = store.composer_selected_text.get_untracked();
        let prefill = if !sr.trim().is_empty() { sr } else {
            let (cur, (a, b)) = (store.composer_draft.get(), store.composer_selection.get());
            let (s, e) = (utf16_to_byte_offset(&cur, a.min(b)), utf16_to_byte_offset(&cur, a.max(b)));
            if s < e && e <= cur.len() { cur[s..e].to_string() } else { String::new() }
        };
        store.insert_link_text.set(prefill);
        store.insert_link_url.set(String::new());
        store.overlay.set(Some(ActiveOverlay::InsertLink));
    };
    fn desktop_icon_btn(id: &str, icon: I, tip_key: &'static str, s: ClientStore, act: impl Fn() -> bool + Copy + 'static, cb: impl Fn() + 'static) -> View => {
        let touch = s.viewport.get_untracked().is_touch;
        let (sz, rad, isz) = if touch { (44.0, 10.0, 17.5) } else { (28.0, 7.0, 15.5) };
        ui_pressable(id, cb).w(px(sz)).h(px(sz)).rounded(px(rad))
            .bg(move || [P::transparent(), P::accent_soft()][act() as usize])
            .hover(move |st| st.bg(move || [P::subtle(), P::accent_soft()][act() as usize]))
            .tooltip(oarchat_tooltip(move || SharedString::from(s.tr(tip_key))))
            .items_center().justify_center()
            .child(tide_icon(icon, isz, move || [P::ink3(), P::accent()][act() as usize]))
    };
    fn mobile_thumb_icon_btn(id: &str, icon: I, isz: f32, tip_key: &'static str, s: ClientStore, cb: impl Fn() + 'static) -> View => {
        let tile = view().w(px(38.0)).h(px(36.0)).rounded(px(10.0)).bg(P::surface()).border_1().border_color(P::line())
            .hover(|st| st.bg(P::subtle()).border_color(P::line_strong())).items_center().justify_center()
            .child(tide_icon(icon, isz, P::ink2()));
        ui_pressable(id, cb).flex_shrink_0().w(px(44.0)).h(px(44.0)).items_center().justify_center()
            .tooltip(oarchat_tooltip(move || SharedString::from(s.tr(tip_key)))).child(tile)
    };
    fn mobile_thumb_text_chip(id: &str, lbl: &'static str, act: impl Fn() -> bool + Copy + 'static, tip: impl Fn() -> SharedString + 'static, cb: impl Fn() + 'static) -> View => {
        let txt = text(lbl).text_size(px(13.0)).font_weight(FontWeight::SEMIBOLD)
            .text_color(move || [P::ink2(), P::accent()][act() as usize]);
        let tile = view().min_w(px(38.0)).h(px(36.0)).px(px(10.0)).rounded(px(10.0))
            .bg(move || [P::surface(), P::accent_soft()][act() as usize]).border_1()
            .border_color(move || [P::line(), P::accent_border()][act() as usize])
            .items_center().justify_center().child(txt);
        ui_pressable(id, cb).flex_shrink_0().min_w(px(44.0)).h(px(44.0)).px(px(3.0)).py(px(4.0))
            .items_center().justify_center().tooltip(oarchat_tooltip(tip)).child(tile)
    };
    fn filter_slash_modes(s: ClientStore, query: &str) -> Vec<SlashSpec> => {
        let q = query.trim().to_lowercase();
        if q.is_empty() { return SLASH_MODES.to_vec(); }
        SLASH_MODES.iter().copied().filter(|sp| {
            sp.aliases.iter().any(|a| a.contains(&q)) || s.tr(sp.tk).to_lowercase().contains(&q) || s.tr(sp.dk).to_lowercase().contains(&q)
        }).collect()
    };
    fn is_slash_action_kind(k: ComposerBlockKind) -> bool => {
        matches!(
            k,
            ComposerBlockKind::Remind
                | ComposerBlockKind::Status
                | ComposerBlockKind::Dnd
                | ComposerBlockKind::Note
                | ComposerBlockKind::Issue
                | ComposerBlockKind::Me
                | ComposerBlockKind::Meet
        )
    };
    /// Unified ordered list of selectable `/` popup items matching visual display order:
    /// 1) Built-in action commands  2) Enabled custom slash commands  3) Formatting blocks.
    fn collect_slash_nav_items(s: ClientStore, query: &str) -> Vec<SlashNavItem> => {
        let modes = filter_slash_modes(s, query);
        let q_low = query.trim().to_lowercase();
        let custom_cmds: Vec<oarchat_protocol::CustomSlashCommandDto> = s
            .custom_slash_commands
            .with(|list| {
                list.iter()
                    .filter(|c| {
                        c.enabled
                            && (q_low.is_empty()
                                || c.command.to_lowercase().contains(&q_low)
                                || c.description.to_lowercase().contains(&q_low))
                    })
                    .cloned()
                    .collect()
            });
        let mut out = Vec::with_capacity(modes.len() + custom_cmds.len());
        let mut added_custom = false;
        for sp in modes {
            if !is_slash_action_kind(sp.kind) && !added_custom {
                added_custom = true;
                for cc in &custom_cmds {
                    out.push(SlashNavItem::Custom(cc.clone()));
                }
            }
            out.push(SlashNavItem::Builtin(sp));
        }
        if !added_custom {
            for cc in custom_cmds {
                out.push(SlashNavItem::Custom(cc));
            }
        }
        out
    };
    fn apply_source_custom_slash(s: ClientStore, cmd_name: &str) => {
        let insert_txt = format!("/{cmd_name} ");
        let cur = s.composer_draft.get_untracked();
        let sel = s.composer_selection.get_untracked();
        let (next, u16_caret) = if let Some((sp, cb, _)) = source_slash_query_at_caret(&cur, sel) {
            let prefix = &cur[..sp];
            let suffix = &cur[cb..];
            let caret = prefix.encode_utf16().count() + insert_txt.encode_utf16().count();
            (format!("{prefix}{insert_txt}{suffix}"), caret)
        } else {
            let combined = format!("{cur}{insert_txt}");
            let caret = combined.encode_utf16().count();
            (combined, caret)
        };
        apply_source_draft_update(s, next, Some((u16_caret, u16_caret)));
    };
    pub(crate) fn wrap_idx(cur: usize, len: usize, delta: i32) -> usize => {
        let c = cur.min(len - 1);
        if delta > 0 { (c + 1) % len } else if c == 0 { len - 1 } else { c - 1 }
    };
    fn render_mode_banner(s: ClientStore, compact: bool, touch: bool) -> impl IntoElement => dynamic(move || {
        let csz = [24.0, 44.0][touch as usize];
        let close_btn = |cb: Box<dyn Fn()>| {
            ui_pressable("composer-mode-cancel", cb).flex_shrink_0().w(px(csz)).h(px(csz))
                .rounded(px(R::XS)).hover(|st| st.bg(P::well())).items_center().justify_center()
                .child(tide_icon(I::Close, 13.0, P::ink2()))
        };
        let frame = |v: View, bc: AdaptiveColor| if compact {
            v.mb(px(7.0)).rounded(px(R::MD)).border_1().border_color(bc)
        } else {
            v.border_b_1().border_color(P::line())
        };
        if let Some(edit_id) = s.editing_message_id.get() {
            let orig_raw = s.editing_original_body.with(|o| {
                if !o.trim().is_empty() {
                    o.clone()
                } else {
                    s.find_message_body_untracked(edit_id).unwrap_or_default()
                }
            });
            let preview = crate::mentions_view::strip_markdown_fast(&orig_raw);
            let has_preview = !preview.trim().is_empty();
            let title_row = ui_row(5.0)
                .w_full()
                .overflow_hidden()
                .child(view().flex_shrink_0().child(tide_icon(I::Edit, 12.0, P::accent())))
                .child(
                    ui_txt(s.t("nshComposerEditing"), 12.0, FontWeight::SEMIBOLD, P::accent())
                        .truncate()
                        .line_height(px(16.0)),
                );
            let mut col = view()
                .flex_1()
                .min_w(px(0.0))
                .flex_col()
                .gap(px(1.0))
                .overflow_hidden()
                .child(title_row);
            if has_preview {
                col = col.child(
                    text(preview)
                        .truncate()
                        .text_size(px(12.0))
                        .line_height(px(16.0))
                        .text_color(P::ink2()),
                );
            }
            let accent_bar = view()
                .w(px(2.5))
                .h(px(if has_preview { 26.0 } else { 16.0 }))
                .mr(px(8.0))
                .flex_shrink_0()
                .rounded(px(R::FULL))
                .bg(P::accent());
            let b = ui_row(4.0)
                .test_id("composer-mode-banner")
                .w_full()
                .pl(px(10.0))
                .pr(px([8.0, 4.0][touch as usize]))
                .py(px([7.0, 6.0][touch as usize]))
                .bg(if compact { P::subtle() } else { P::accent_soft() })
                .items_center()
                .child(accent_bar)
                .child(col)
                .child(close_btn(Box::new(move || cancel_editing_in_composer(s))));
            return enter_bar_up(
                frame(b, P::accent_border()).key("composer-banner-edit"),
                s.viewport.get_untracked().reduce_motion,
            );
        }
        if let Some(quote) = s.active_reply_target() {
            let sender = if quote.sender_name.trim().is_empty() {
                s.tr("memberDefaultName")
            } else {
                quote.sender_name.trim().to_string()
            };
            let plain = crate::mentions_view::strip_markdown_fast(&quote.text);
            let preview = if !plain.is_empty() {
                plain
            } else if quote.attachment_count > 0 {
                s.tr_plural("attachmentCount", quote.attachment_count as i64, &[])
            } else {
                s.tr("nshQuotedMessageFallback")
            };
            let clear_cb = move || s.clear_reply_target(None);
            if compact {
                let clear_sz = [36.0, 44.0][touch as usize];
                let clear_btn = ui_pressable("composer-reply-clear", clear_cb)
                    .flex_shrink_0()
                    .w(px(clear_sz))
                    .h(px(clear_sz))
                    .rounded(px(R::XS))
                    .hover(|st| st.bg(P::well()))
                    .tooltip(oarchat_tooltip(move || SharedString::from(s.tr("close"))))
                    .items_center()
                    .justify_center()
                    .child(tide_icon(I::Close, 16.0, P::ink3()));
                let col = view()
                    .flex_1()
                    .min_w(px(0.0))
                    .flex_col()
                    .gap(px(1.0))
                    .overflow_hidden()
                    .child(
                        ui_txt(
                            s.tr_args("nshComposerReplyingTo", &[("sender", &sender)]),
                            12.0,
                            FontWeight::SEMIBOLD,
                            P::accent(),
                        )
                        .truncate()
                        .line_height(px(16.0)),
                    )
                    .child(
                        text(preview)
                            .truncate()
                            .text_size(px(12.0))
                            .line_height(px(16.0))
                            .text_color(P::ink2()),
                    );
                let banner = view()
                    .key("composer-banner-reply-mobile")
                    .test_id("mobile-composer-reply-banner")
                    .w_full()
                    .mb(px(7.0))
                    .pl(px(10.0))
                    .pr(px(4.0))
                    .py(px(6.0))
                    .rounded(px(R::MD))
                    .bg(P::subtle())
                    .border_1()
                    .border_color(P::line())
                    .flex_row()
                    .items_center()
                    .child(
                        view()
                            .w(px(2.5))
                            .h(px(26.0))
                            .mr(px(8.0))
                            .flex_shrink_0()
                            .rounded(px(R::FULL))
                            .bg(P::accent()),
                    )
                    .child(col)
                    .child(clear_btn);
                return enter_bar_up(banner, s.viewport.get_untracked().reduce_motion);
            }
            let clear_btn = ui_pressable("composer-reply-clear", clear_cb)
                .flex_shrink_0()
                .ml(px(4.0))
                .w(px(24.0))
                .h(px(24.0))
                .rounded(px(R::XS))
                .hover(|st| st.bg(P::well()))
                .tooltip(oarchat_tooltip(move || SharedString::from(s.tr("close"))))
                .items_center()
                .justify_center()
                .child(tide_icon(I::Close, 14.0, P::ink3()));
            let body = view()
                .flex_1()
                .min_w(px(0.0))
                .flex_row()
                .items_center()
                .gap(px(4.0))
                .child(
                    view()
                        .min_w(px(0.0))
                        .flex_shrink_0()
                        .max_w(px(180.0))
                        .overflow_hidden()
                        .child(
                            ui_txt(
                                s.tr_args("nshComposerReplyingPrefix", &[("sender", &sender)]),
                                12.0,
                                FontWeight::SEMIBOLD,
                                P::ink2(),
                            )
                            .truncate()
                            .line_height(px(16.0)),
                        ),
                )
                .child(
                    view()
                        .flex_1()
                        .min_w(px(0.0))
                        .overflow_hidden()
                        .child(
                            text(preview)
                                .truncate()
                                .text_size(px(12.0))
                                .line_height(px(16.0))
                                .text_color(P::ink3()),
                        ),
                );
            let banner = view()
                .key("composer-banner-reply-desktop")
                .test_id("composer-reply-banner")
                .w_full()
                .pl(px(12.0))
                .pr(px(8.0))
                .py(px(8.0))
                .bg(P::subtle())
                .border_b_1()
                .border_color(P::line())
                .flex_row()
                .items_center()
                .child(
                    view()
                        .w(px(2.5))
                        .h(px(16.0))
                        .mr(px(8.0))
                        .flex_shrink_0()
                        .rounded(px(R::FULL))
                        .bg(P::accent()),
                )
                .child(
                    view()
                        .mr(px(5.0))
                        .flex_shrink_0()
                        .child(tide_icon(I::Reply, 14.0, P::accent())),
                )
                .child(body)
                .child(clear_btn);
            return enter_bar_up(banner, s.viewport.get_untracked().reduce_motion);
        }
        view().key("composer-banner-none")
    });
    fn commit_main_composer_ime(store: ClientStore, h: &ComposerRichHandle, source_iref: ElementRef) => {
        if !store.composer_preview_mode.get_untracked() {
            if store.markdown_source_mode.get_untracked() {
                source_iref.commit_composition();
            } else {
                if store.composer_composing.get_untracked() || h.session.composing() {
                    h.session.blur();
                }
                let _ = h.sync_to_store(store);
            }
        }
        store.composer_composing.set(false);
    };
    fn render_desktop_fmt_bar(s: ClientStore, h: ComposerRichHandle, source_iref: ElementRef, mask: Memo<u16>, compact: bool) -> impl IntoElement => {
        when(move || !compact && s.formatting_bar_open.get(), move || {
            let is_mac = nsh_core::prelude::try_apple_keys().unwrap_or(cfg!(target_os = "macos"));
            let sep = || view().px(px(5.0)).child(view().w(px(1.0)).h(px(15.0)).bg(P::line_strong()));
            let mut left = ui_row(4.0).flex_1().min_w(px(0.0)).flex_wrap();
            for mode in ALL_FORMATTING_MODES {
                let mb = ComposerRichHandle::mode_bit(mode);
                let tip = move || {
                    let base = s.tr(mode.i18n_label_key());
                    SharedString::from(mode.shortcut_hint(is_mac).map_or(base.clone(), |k| format!("{base} ({k})")))
                };
                let btn = ui_pressable(&format!("fmt-{}", mode.id()), move || {
                    if !s.composer_preview_mode.get() { apply_composer_markdown_mode(s, mode); }
                }).cursor(move || if s.composer_preview_mode.get() { Cursor::Default } else { Cursor::Pointer })
                  .w(px(28.0)).h(px(28.0)).rounded(px(7.0))
                  .bg(move || [P::transparent(), P::accent_soft()][((mask.get() & mb) != 0) as usize])
                  .border_1().border_color(move || [P::transparent(), P::accent_border()][((mask.get() & mb) != 0) as usize])
                  .hover(move |st| st.bg(move || {
                      if s.composer_preview_mode.get() { P::transparent() }
                      else if (mask.get() & mb) != 0 { P::accent_soft() } else { P::well() }
                  }))
                  .tooltip(oarchat_tooltip(tip)).items_center().justify_center()
                  .child(tide_icon(fmt_icon(mode), 14.5, move || {
                      if s.composer_preview_mode.get() { P::ink4() }
                      else if (mask.get() & mb) != 0 { P::accent() } else { P::ink3() }
                  }));
                left = left.child(btn);
                if mode == MarkdownMode::Heading { left = left.child(sep()); }
            }
            let h_cb = h.clone();
            let code_pill = when(
                move || !s.composer_preview_mode.get() && !s.markdown_source_mode.get() && h_cb.is_caret_in_code_block(),
                move || {
                    view()
                        .test_id("composer-code-block-hint")
                        .flex_shrink_0()
                        .px(px(7.0))
                        .py(px(2.5))
                        .rounded(px(5.0))
                        .bg(P::paper2())
                        .border_1()
                        .border_color(P::line())
                        .child(ui_txt(
                            s.t("composerCodeBlockEnterHint"),
                            11.0,
                            FontWeight::MEDIUM,
                            P::ink3(),
                        ))
                },
            );
            let h_src = h.clone();
            let src_btn = ui_pressable("composer-source-mode-toggle", move || {
                commit_main_composer_ime(s, &h_src, source_iref);
                s.markdown_source_mode.set(!s.markdown_source_mode.get_untracked());
                crate::live_api_ext::sync_preferences(s);
            }).flex_shrink_0().h(px(25.0)).px(px(7.0)).rounded(px(6.5))
              .bg(move || [P::transparent(), P::accent_soft()][s.markdown_source_mode.get() as usize])
              .border_1().border_color(move || [P::transparent(), P::accent_border()][s.markdown_source_mode.get() as usize])
              .hover(|st| st.bg(P::well()))
              .tooltip(oarchat_tooltip(move || SharedString::from(s.tr("composerToggleMarkdownSource"))))
              .flex_row().items_center().gap(px(4.0))
              .child(tide_icon(I::FileCode, 13.0, move || [P::ink3(), P::accent()][s.markdown_source_mode.get() as usize]))
              .child(ui_txt(
                  move || s.tr(if s.markdown_source_mode.get() { "composerMarkdownSourceMode" } else { "composerMarkdownWysiwygMode" }),
                  11.0, FontWeight::MEDIUM, P::ink3(),
              ).text_color(move || [P::ink3(), P::accent()][s.markdown_source_mode.get() as usize]));
            let h_prv = h.clone();
            let prv = ui_pressable("composer-preview-toggle", move || {
                commit_main_composer_ime(s, &h_prv, source_iref);
                s.composer_preview_mode.set(!s.composer_preview_mode.get_untracked());
            })
                .flex_shrink_0().h(px(25.0)).px(px(7.0)).rounded(px(6.5))
                .bg(move || [P::transparent(), P::accent_soft()][s.composer_preview_mode.get() as usize])
                .border_1().border_color(move || [P::transparent(), P::accent_border()][s.composer_preview_mode.get() as usize])
                .hover(|st| st.bg(P::well()))
                .tooltip(oarchat_tooltip(move || {
                    let k = if s.composer_preview_mode.get() { "hidePreview" } else { "showPreview" };
                    SharedString::from(format!("{} ({})", s.tr(k), if is_mac { "⌘⇧P" } else { "Ctrl+Alt+P" }))
                }))
                .flex_row().items_center().gap(px(4.0))
                .child(dynamic(move || {
                    let a = s.composer_preview_mode.get();
                    tide_icon([I::Eye, I::EyeOff][a as usize], 13.5, [P::ink3(), P::accent()][a as usize])
                }))
                .child(ui_txt(
                    move || s.tr(if s.composer_preview_mode.get() { "hidePreview" } else { "showPreview" }),
                    11.0, FontWeight::MEDIUM, P::ink3(),
                ).text_color(move || [P::ink3(), P::accent()][s.composer_preview_mode.get() as usize]));
            let bar = ui_row(6.0).test_id("composer-format-bar").w_full().px(px(12.0)).py(px(6.0))
                .bg(P::subtle()).border_b_1().border_color(P::line()).justify_between()
                .child(left).child(ui_row(4.0).flex_shrink_0().child(code_pill).child(sep()).child(src_btn).child(prv));
            enter_surface_fade(bar, s.viewport.get_untracked().reduce_motion)
        })
    };
    fn render_mobile_fmt_strip(s: ClientStore, h: ComposerRichHandle, source_iref: ElementRef, mask: Memo<u16>, compact: bool) -> impl IntoElement => {
        when(move || compact && s.formatting_bar_open.get(), move || {
            let mk_tile = |id: &str, tip: Box<dyn Fn() -> SharedString>, act: Box<dyn Fn() -> bool>, ic: AnyElement, cb: Box<dyn Fn()>| {
                let a1 = Rc::new(act);
                let (abg, abc) = (a1.clone(), a1);
                let tile = view().w(px(38.0)).h(px(36.0)).rounded(px(10.0))
                    .bg(move || [P::surface(), P::accent_soft()][abg() as usize])
                    .border_1().border_color(move || [P::line(), P::accent_border()][abc() as usize])
                    .items_center().justify_center().child(ic);
                ui_pressable(id, cb).flex_shrink_0().w(px(44.0)).h(px(44.0))
                    .items_center().justify_center().tooltip(oarchat_tooltip(tip)).child(tile)
            };
            let mut row = ui_row(0.0);
            for mode in ALL_FORMATTING_MODES {
                let mb = ComposerRichHandle::mode_bit(mode);
                let ic = tide_icon(fmt_icon(mode), 16.0, move || [P::ink2(), P::accent()][((mask.get() & mb) != 0) as usize]).into_element();
                row = row.child(mk_tile(
                    &format!("fmt-{}", mode.id()),
                    Box::new(move || SharedString::from(s.tr(mode.i18n_label_key()))),
                    Box::new(move || (mask.get() & mb) != 0),
                    ic,
                    Box::new(move || { if !s.composer_preview_mode.get() { apply_composer_markdown_mode(s, mode); } }),
                ));
            }
            let h_src = h.clone();
            let src_ic = tide_icon(I::FileCode, 16.0, move || [P::ink2(), P::accent()][s.markdown_source_mode.get() as usize]).into_element();
            row = row.child(mk_tile(
                "composer-source-mode-toggle",
                Box::new(move || SharedString::from(s.tr("composerToggleMarkdownSource"))),
                Box::new(move || s.markdown_source_mode.get()),
                src_ic,
                Box::new(move || {
                    commit_main_composer_ime(s, &h_src, source_iref);
                    s.markdown_source_mode.set(!s.markdown_source_mode.get_untracked());
                    crate::live_api_ext::sync_preferences(s);
                }),
            ));
            let h_prv = h.clone();
            let prv_ic = dynamic(move || {
                let a = s.composer_preview_mode.get();
                tide_icon([I::Eye, I::EyeOff][a as usize], 16.0, [P::ink2(), P::accent()][a as usize])
            }).into_element();
            row = row.child(mk_tile(
                "composer-preview-toggle",
                Box::new(move || SharedString::from(s.tr(if s.composer_preview_mode.get() { "hidePreview" } else { "showPreview" }))),
                Box::new(move || s.composer_preview_mode.get()),
                prv_ic,
                Box::new(move || {
                    commit_main_composer_ime(s, &h_prv, source_iref);
                    s.composer_preview_mode.set(!s.composer_preview_mode.get_untracked());
                }),
            ));
            let sc = scroll().horizontal().bounces(false).oarchat_horizontal_scroll().w_full().fading_edge_length(|| nsh_core::FadingEdge::both(px(16.0))).child(row);
            let strip = view().test_id("mobile-composer-format-strip").w_full().px(px(7.0)).pb(px(2.0)).border_t_1().border_color(P::line()).child(sc);
            enter_bar_up(strip, s.viewport.get_untracked().reduce_motion)
        })
    };
    fn normalize_prosemirror_line(line: &str) -> String => {
        let mut out = String::with_capacity(line.len());
        let mut chars = line.trim().chars().peekable();
        while let Some(c) = chars.next() {
            if c == '\\'
                && let Some(&next) = chars.peek()
                && matches!(
                    next,
                    '\\' | '*' | '_' | '[' | ']' | '`' | '#' | '~' | '|' | '<' | '>' | '-' | '+' | '.' | '!' | '(' | ')' | '{' | '}'
                )
            {
                out.push(next);
                chars.next();
            } else {
                out.push(c);
            }
        }
        out
    };
    pub(crate) fn strip_pasted_from_draft(cur: &str, pasted: &str) -> String => {
        let cur_n = cur.replace("\r\n", "\n").replace('\r', "\n");
        let past_n = pasted.replace("\r\n", "\n").replace('\r', "\n");
        let clean_empty_fence = |s: String| -> String {
            let t = s.trim();
            let non_empty: Vec<&str> = t.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
            if non_empty.len() == 2 && non_empty[0].starts_with("```") && non_empty[1] == "```" {
                String::new()
            } else {
                t.to_string()
            }
        };
        if cur_n.contains(&past_n) {
            return clean_empty_fence(cur_n.replacen(&past_n, "", 1));
        }
        let past_trim = past_n.trim();
        if !past_trim.is_empty() && cur_n.contains(past_trim) {
            return clean_empty_fence(cur_n.replacen(past_trim, "", 1));
        }
        // WYSIWYG RichEditor may split single-newline pasted lines into paragraphs (`\n\n`),
        // wrap them inside a fenced code block, or backslash-escape Markdown punctuation
        // (`\_`, `\*`, `\[`, `\]`, `\\`, etc.) while keeping surrounding context lines.
        let past_lines: Vec<String> = past_trim
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .map(str::to_string)
            .collect();
        if past_lines.is_empty() {
            return cur.to_string();
        }
        let raw_lines: Vec<&str> = cur_n.lines().collect();
        let non_empty: Vec<(usize, String)> = raw_lines
            .iter()
            .enumerate()
            .filter_map(|(i, l)| {
                let t = l.trim();
                if t.is_empty() || t.starts_with("```") {
                    None
                } else {
                    Some((i, normalize_prosemirror_line(t)))
                }
            })
            .collect();
        if non_empty.len() == past_lines.len()
            && non_empty
                .iter()
                .zip(&past_lines)
                .all(|((_, norm), p)| norm == p)
        {
            return String::new();
        }
        // Contiguous subsequence match with surrounding context preserved
        if non_empty.len() > past_lines.len() {
            for win_start in 0..=non_empty.len() - past_lines.len() {
                if non_empty[win_start..win_start + past_lines.len()]
                    .iter()
                    .zip(&past_lines)
                    .all(|((_, norm), p)| norm == p)
                {
                    let drop_start = non_empty[win_start].0;
                    let drop_end = non_empty[win_start + past_lines.len() - 1].0;
                    let mut kept: Vec<&str> = Vec::with_capacity(raw_lines.len());
                    for (idx, line) in raw_lines.iter().enumerate() {
                        if idx < drop_start || idx > drop_end {
                            kept.push(line);
                        }
                    }
                    // Strip an empty fence pair left behind if pasted lines lived in a fence
                    let joined = kept.join("\n");
                    return clean_empty_fence(joined);
                }
            }
        }
        // Inline paste appended to an existing prefix line (e.g. "See log: " + first line)
        if past_lines.len() >= 2 && non_empty.len() >= past_lines.len() {
            for win_start in 0..=non_empty.len() - past_lines.len() {
                let (first_idx, ref first_norm) = non_empty[win_start];
                let rest_match = non_empty[win_start + 1..win_start + past_lines.len()]
                    .iter()
                    .zip(&past_lines[1..])
                    .all(|((_, norm), p)| norm == p);
                if rest_match && first_norm.ends_with(&past_lines[0]) {
                    let prefix_norm = first_norm[..first_norm.len() - past_lines[0].len()].trim_end();
                    let drop_end = non_empty[win_start + past_lines.len() - 1].0;
                    let mut kept: Vec<String> = Vec::with_capacity(raw_lines.len());
                    for (idx, line) in raw_lines.iter().enumerate() {
                        if idx == first_idx {
                            if !prefix_norm.is_empty() {
                                kept.push(prefix_norm.to_string());
                            }
                        } else if idx < first_idx || idx > drop_end {
                            kept.push((*line).to_string());
                        }
                    }
                    return clean_empty_fence(kept.join("\n"));
                }
            }
        }
        cur.to_string()
    };
    fn convert_large_paste_to_attachment(store: ClientStore, pasted: String) => {
        let max_bytes = store.effective_max_upload_bytes_untracked();
        convert_large_paste_to_attachment_with_limit(store, pasted, max_bytes);
    };
    fn convert_large_paste_to_attachment_with_limit(
        store: ClientStore,
        pasted: String,
        max_upload_bytes: u64,
    ) => {
        let _ = convert_text_to_snippet_attachment_inner(
            store,
            pasted,
            SnippetDraftAction::StripExisting,
            false,
            max_upload_bytes,
        );
    };
    pub fn convert_composer_draft_to_snippet(store: ClientStore, record_undo: bool) -> bool => {
        if store.editing_message_id.get_untracked().is_some() {
            return false;
        }
        let draft = store.composer_draft.get_untracked();
        if draft.trim().is_empty() {
            return false;
        }
        let max_bytes = store.effective_max_upload_bytes_untracked();
        let ok = convert_text_to_snippet_attachment_inner(
            store,
            draft,
            SnippetDraftAction::ClearAll,
            record_undo,
            max_bytes,
        );
        if ok && store.viewport_flags_memo.get_untracked().is_compact_shell {
            store.composer_expanded.set(false);
        }
        ok
    };
    pub fn undo_auto_converted_snippet(store: ClientStore) -> bool => {
        let Some((att_id, orig_text)) = store.composer_auto_convert_undo.get_untracked() else {
            return false;
        };
        let is_uploading = store
            .upload_items
            .with_untracked(|list| list.iter().any(|u| u.id == att_id));
        if is_uploading {
            crate::live_api_ext::cancel_composer_upload_item(store, ComposerScope::Main, att_id);
        }
        let restored = {
            let cur = store.composer_draft.get_untracked();
            if cur.trim().is_empty() {
                orig_text
            } else {
                format!("{cur}\n{orig_text}")
            }
        };
        let end_u16 = restored.encode_utf16().count();
        batch(|| {
            store.composer_auto_convert_undo.set(None);
            store.composer_large_paste.set(None);
            store.pending_attachments.update(|list| {
                list.retain(|a| a.id != att_id);
            });
            apply_source_draft_update(store, restored, Some((end_u16, end_u16)));
        });
        true
    };
    fn convert_text_to_snippet_attachment_inner(
        store: ClientStore,
        pasted: String,
        draft_action: SnippetDraftAction,
        record_undo: bool,
        max_upload_bytes: u64,
    ) -> bool => {
        if store.editing_message_id.get_untracked().is_some() {
            return false;
        }
        let size_bytes = pasted.len() as u64;
        if size_bytes == 0 {
            return false;
        }
        let (filename, mime) = crate::state::suggest_long_message_snippet_file(&pasted);
        let quota_snap = store.workspace_storage_quota_snapshot_untracked();
        if quota_snap.as_ref().is_some_and(|q| q.is_frozen) {
            store.present_upload_quota_blocked(
                crate::state::UploadQuotaSource::ChatAttachment,
                crate::state::UploadQuotaBlockReason::WorkspaceFrozen,
                vec![crate::state::RejectedUploadFile {
                    name: filename,
                    size_bytes: Some(size_bytes),
                    reason: crate::state::UploadQuotaBlockReason::WorkspaceFrozen,
                }],
                0,
                max_upload_bytes,
                Some(size_bytes),
            );
            return false;
        }
        if size_bytes > max_upload_bytes {
            store.present_upload_quota_blocked(
                crate::state::UploadQuotaSource::ChatAttachment,
                crate::state::UploadQuotaBlockReason::SingleFileLimitExceeded,
                vec![crate::state::RejectedUploadFile {
                    name: filename,
                    size_bytes: Some(size_bytes),
                    reason: crate::state::UploadQuotaBlockReason::SingleFileLimitExceeded,
                }],
                0,
                max_upload_bytes,
                Some(size_bytes),
            );
            return false;
        }
        if let Some(q) = quota_snap
            && q.quota_bytes > 0
            && size_bytes > q.remaining_bytes
        {
            store.present_upload_quota_blocked(
                crate::state::UploadQuotaSource::ChatAttachment,
                crate::state::UploadQuotaBlockReason::WorkspaceStorageExceeded,
                vec![crate::state::RejectedUploadFile {
                    name: filename,
                    size_bytes: Some(size_bytes),
                    reason: crate::state::UploadQuotaBlockReason::WorkspaceStorageExceeded,
                }],
                0,
                max_upload_bytes,
                Some(size_bytes),
            );
            return false;
        }
        if store.remaining_attachment_slots_untracked(ComposerScope::Main) == 0 {
            let max_s = MAX_ATTACHMENTS_PER_MSG.to_string();
            store.show_toast(
                store.tr_args("composerMaxAttachmentsError", &[("count", &max_s)]),
                OpsToastTone::Error,
            );
            return false;
        }
        let upload_target = if store.live_mode.get_untracked() {
            let Some(target) = crate::live_api_ext::AttachmentUploadTarget::capture(store) else {
                store.show_toast(store.tr("composerLargePasteOffline"), OpsToastTone::Error);
                return false;
            };
            Some(target)
        } else {
            None
        };

        let cur = store.composer_draft.get_untracked();
        let next_draft = match draft_action {
            SnippetDraftAction::ClearAll => String::new(),
            SnippetDraftAction::StripExisting => strip_pasted_from_draft(&cur, &pasted),
            SnippetDraftAction::KeepUntouched => cur.clone(),
        };
        let next_u16 = next_draft.encode_utf16().count();
        let undo_copy = record_undo.then(|| pasted.clone());
        let preview_copy = pasted.clone();
        let bytes = pasted.into_bytes();
        batch(|| {
            store.composer_large_paste.set(None);
            if cur != next_draft {
                apply_source_draft_update(store, next_draft, Some((next_u16, next_u16)));
            }
        });
        if let Some(target) = upload_target {
            if let Some(upload_id) = crate::live_api_ext::upload_file_and_attach_to_target_returning_id(
                store,
                target,
                filename,
                mime,
                bytes,
            ) && let Some(orig) = undo_copy
            {
                store.composer_auto_convert_undo.set(Some((upload_id, orig)));
            }
        } else {
            let att_id = Uuid::new_v4();
            store.cache_inline_snippet_preview(att_id, &preview_copy);
            store.cache_local_snippet_body(att_id, preview_copy);
            batch(|| {
                store.pending_attachments.update(|list| {
                    list.push(AttachmentItem {
                        id: att_id,
                        name: filename,
                        mime,
                        size_bytes,
                        width: None,
                        height: None,
                        thumbhash: None,
                    });
                });
                if let Some(orig) = undo_copy {
                    store.composer_auto_convert_undo.set(Some((att_id, orig)));
                }
            });
            store.show_toast(store.tr("composerLargePasteConverted"), OpsToastTone::Success);
        }
        true
    };
    pub(crate) fn render_quiet_char_counter(
        store: ClientStore,
        test_id: &'static str,
        draft_sig: Signal<String>,
        compact: bool,
    ) -> View => {
        view().flex_shrink_0().child(dynamic(move || {
            let _loc = store.locale.get();
            let max_chars = store.effective_max_message_chars();
            let count = draft_sig.with(|d| d.trim().chars().count());
            let warn_at = (max_chars * 4) / 5;
            if count < warn_at {
                return view().key("char-counter-hidden");
            }
            let over = count > max_chars;
            let count_s = crate::state::format_grouped_usize(count);
            let max_s = crate::state::format_grouped_usize(max_chars);
            let label = if compact && over {
                format!("+{}", crate::state::format_grouped_usize(count - max_chars))
            } else {
                format!("{count_s} / {max_s}")
            };
            if over {
                view()
                    .key("char-counter-over")
                    .test_id(test_id)
                    .px(px(7.0))
                    .py(px(1.5))
                    .rounded(px(R::FULL))
                    .bg(P::amber_soft())
                    .items_center()
                    .justify_center()
                    .child(
                        text(label)
                            .font_family(TideFontFamilies::MONO)
                            .tabular_nums()
                            .text_size(px(11.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(P::amber_text()),
                    )
            } else {
                view()
                    .key("char-counter-warn")
                    .test_id(test_id)
                    .px(px(4.0))
                    .items_center()
                    .justify_center()
                    .child(
                        text(label)
                            .font_family(TideFontFamilies::MONO)
                            .tabular_nums()
                            .text_size(px(11.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(P::ink3()),
                    )
            }
        }))
    };
    fn render_over_limit_bar(
        s: ClientStore,
        compact: bool,
        touch: bool,
        in_focus_sheet: bool,
    ) -> impl IntoElement => dynamic(move || {
        let _loc = s.locale.get();
        if compact && !in_focus_sheet && s.composer_expanded.get() {
            return view().key("composer-over-limit-deferred-to-sheet");
        }
        let max_chars = s.effective_max_message_chars();
        let (count, draft_snap) = s.composer_draft.with(|d| {
            let trimmed = d.trim();
            let c = trimmed.chars().count();
            (c, (c > max_chars).then(|| trimmed.to_string()))
        });
        let Some(draft_text) = draft_snap else {
            return view().key("composer-over-limit-none");
        };
        let over = count.saturating_sub(max_chars);
        let max_s = crate::state::format_grouped_usize(max_chars);
        let over_s = crate::state::format_grouped_usize(over);
        let is_editing = s.editing_message_id.get().is_some();
        let (suggested_name, _) = crate::state::suggest_long_message_snippet_file(&draft_text);
        let chunk_budget = max_chars.saturating_sub(8).max(1);
        let split_count = crate::state::split_long_message_chunks(&draft_text, chunk_budget).len().max(2);
        let split_s = split_count.to_string();

        let title_txt = if compact {
            s.tr_args("composerOverLimitShort", &[("over", &over_s)])
        } else {
            s.tr_args("composerOverLimitTitle", &[("max", &max_s), ("over", &over_s)])
        };
        let file_chip = view()
            .flex_shrink_0()
            .px(px(6.0))
            .py(px(1.5))
            .rounded(px(4.0))
            .bg(P::well())
            .child(
                text(suggested_name)
                    .font_family(TideFontFamilies::MONO)
                    .text_size(px(10.5))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(P::ink2()),
            );
        let left_head = ui_row(6.0)
            .w_full()
            .items_center()
            .child(
                view()
                    .flex_shrink_0()
                    .w(px(6.0))
                    .h(px(6.0))
                    .rounded(px(R::FULL))
                    .bg(P::accent()),
            )
            .child(
                text(title_txt)
                    .flex_1()
                    .min_w(px(0.0))
                    .truncate()
                    .text_size(px(12.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(P::ink()),
            )
            .child(file_chip);
        let mut left_col = ui_col(2.0).flex_1().min_w(px(0.0)).child(left_head);
        if !compact {
            left_col = left_col.child(
                text(s.tr("composerOverLimitHint"))
                    .pl(px(12.0))
                    .truncate()
                    .text_size(px(11.0))
                    .text_color(P::ink3()),
            );
        }

        let btn_h = [28.0, 36.0][touch as usize];
        let hit_h = [28.0, 44.0][touch as usize];
        let split_lbl = if compact {
            s.tr_args("composerSplitSendShort", &[("count", &split_s)])
        } else {
            s.tr_args("composerSplitSend", &[("count", &split_s)])
        };
        let split_btn = ui_pressable("composer-split-send-btn", move || {
            let _ = s.try_send_composer_split();
        })
        .flex_shrink_0()
        .min_h(px(hit_h))
        .items_center()
        .justify_center()
        .child(
            ui_row(5.0)
                .h(px(btn_h))
                .px(px(10.0))
                .rounded(px(R::SM))
                .bg(P::surface())
                .border_1()
                .border_color(P::line_strong())
                .hover(|st| st.bg(P::well()))
                .child(tide_icon(I::Scissors, 12.0, P::ink2()))
                .child(ui_txt(split_lbl, 11.5, FontWeight::MEDIUM, P::ink())),
        );
        let conv_btn = ui_pressable("composer-convert-overflow-btn", move || {
            let _ = convert_composer_draft_to_snippet(s, true);
        })
        .flex_shrink_0()
        .min_h(px(hit_h))
        .items_center()
        .justify_center()
        .child(
            ui_row(5.0)
                .h(px(btn_h))
                .px(px(11.0))
                .rounded(px(R::SM))
                .bg(P::brand_surface())
                .hover(|st| st.bg(P::brand_surface_deep()))
                .child(tide_icon(I::FileCode, 12.5, P::on_brand()))
                .child(ui_txt(
                    s.tr("composerConvertToSnippet"),
                    11.5,
                    FontWeight::SEMIBOLD,
                    P::on_brand(),
                )),
        );

        let bar = if compact {
            let mut c = ui_col(6.0)
                .test_id("composer-over-limit-bar")
                .w_full()
                .px(px(10.0))
                .py(px(8.0))
                .mb(px(7.0))
                .rounded(px(R::MD))
                .bg(P::sheet_bg())
                .border_1()
                .border_color(P::line())
                .child(left_col);
            if !is_editing {
                c = c.child(
                    ui_row(6.0)
                        .w_full()
                        .justify_end()
                        .child(split_btn)
                        .child(conv_btn),
                );
            }
            c
        } else {
            let mut row = ui_row(10.0)
                .test_id("composer-over-limit-bar")
                .w_full()
                .px(px(14.0))
                .py(px(9.0))
                .bg(P::sheet_bg())
                .border_b_1()
                .border_color(P::line())
                .justify_between()
                .items_center()
                .child(left_col);
            if !is_editing {
                row = row.child(
                    ui_row(6.0)
                        .flex_shrink_0()
                        .items_center()
                        .child(split_btn)
                        .child(conv_btn),
                );
            }
            row
        };
        bar.key("composer-over-limit-active")
    });
    fn render_auto_convert_undo_bar(s: ClientStore, compact: bool, touch: bool) -> impl IntoElement => dynamic(move || {
        let _loc = s.locale.get();
        if s.editing_message_id.get().is_some() {
            return view().key("composer-undo-none");
        }
        let Some((att_id, _)) = s.composer_auto_convert_undo.get() else {
            return view().key("composer-undo-none");
        };
        let still_present = s.pending_attachments.with(|l| l.iter().any(|a| a.id == att_id))
            || s.upload_items.with(|l| l.iter().any(|u| u.id == att_id));
        if !still_present {
            return view().key("composer-undo-none");
        }
        let hit_h = [24.0, 40.0][touch as usize];
        let undo_btn = ui_pressable("composer-undo-snippet-btn", move || {
            let _ = undo_auto_converted_snippet(s);
        })
        .flex_shrink_0()
        .min_h(px(hit_h))
        .px(px(8.0))
        .rounded(px(R::SM))
        .bg(P::surface())
        .border_1()
        .border_color(P::line_strong())
        .hover(|st| st.bg(P::well()))
        .items_center()
        .justify_center()
        .child(
            ui_row(4.0)
                .items_center()
                .child(tide_icon(I::RotateCcw, 11.5, P::ink2()))
                .child(ui_txt(s.tr("composerUndoToText"), 11.0, FontWeight::MEDIUM, P::ink())),
        );
        let dismiss_btn = ui_pressable("composer-undo-dismiss-btn", move || {
            s.composer_auto_convert_undo.set(None);
        })
        .flex_shrink_0()
        .w(px([22.0, 36.0][touch as usize]))
        .h(px([22.0, 36.0][touch as usize]))
        .rounded(px(R::XS))
        .hover(|st| st.bg(P::well()))
        .items_center()
        .justify_center()
        .child(tide_icon(I::Close, 12.0, P::ink3()));
        let row = ui_row(8.0)
            .test_id("composer-auto-convert-undo-bar")
            .w_full()
            .px(px(12.0))
            .py(px([5.0, 4.0][touch as usize]))
            .bg(P::sheet_bg())
            .justify_between()
            .items_center()
            .child(
                ui_row(6.0)
                    .flex_1()
                    .min_w(px(0.0))
                    .items_center()
                    .child(tide_icon(I::FileCode, 13.0, P::accent()))
                    .child(
                        text(s.tr("composerAutoConvertedHint"))
                            .flex_1()
                            .min_w(px(0.0))
                            .truncate()
                            .text_size(px(11.5))
                            .text_color(P::ink2()),
                    ),
            )
            .child(ui_row(4.0).flex_shrink_0().child(undo_btn).child(dismiss_btn));
        if compact {
            row.key("composer-undo-active")
                .mb(px(6.0))
                .rounded(px(R::MD))
                .border_1()
                .border_color(P::line())
        } else {
            row.key("composer-undo-active")
                .border_b_1()
                .border_color(P::line())
        }
    });
    fn render_mobile_focus_sheet(
        store: ClientStore,
        profile: ViewportProfile,
        composer_surface_active: Memo<bool>,
        trigger_send: std::rc::Rc<dyn Fn()>,
    ) -> impl IntoElement => when(
        move || store.composer_expanded.get() && composer_surface_active.get(),
        move || {
            let send_cb = trigger_send.clone();
            let focus_ref = element_ref();
            let bsz = profile.chat_body_size();
            let blh = (24.0 * profile.text_scale.clamp(1.0, 1.3)).round();
            let can_send_focus = computed(move || {
                let over = store.composer_draft.with(|d| d.trim().chars().count())
                    > store.effective_max_message_chars();
                if over {
                    return false;
                }
                let text_ready = store.composer_draft.with(|d| !d.trim().is_empty())
                    || store.composer_composing.get();
                if store.editing_message_id.get().is_some() {
                    text_ready
                } else {
                    text_ready
                        || store.pending_attachments.with(|a| !a.is_empty())
                        || crate::media_staging::has_stashed_media_for_scope(store, ComposerScope::Main)
                }
            });
            let is_editing_focus = move || store.editing_message_id.get().is_some();
            let is_up_focus = move || !is_editing_focus() && store.has_active_uploads(ComposerScope::Main);
            let ch_title = move || {
                store.active_channel_meta_memo.with(|m| {
                    m.as_ref().map(|ch| {
                        if ch.kind == "dm" {
                            ch.name.clone()
                        } else {
                            format!("# {}", ch.name)
                        }
                    })
                }).unwrap_or_else(|| store.tr("composerMobileFocusTitle"))
            };
            let close_btn = ui_pressable("composer-mobile-focus-close", move || {
                store.composer_expanded.set(false);
            })
            .min_w(px(56.0))
            .min_h(px(44.0))
            .px(px(6.0))
            .rounded(px(R::SM))
            .hover(|st| st.bg(P::subtle()))
            .items_center()
            .justify_start()
            .child(
                ui_row(4.0)
                    .items_center()
                    .child(tide_icon(I::ChevronDown, 16.0, P::ink2()))
                    .child(ui_txt(
                        store.t("composerMobileFocusClose"),
                        14.0,
                        FontWeight::MEDIUM,
                        P::ink2(),
                    )),
            );
            let convert_btn = when(
                move || !is_editing_focus() && store.composer_draft.with(|d| !d.trim().is_empty()),
                move || {
                    ui_pressable("composer-mobile-focus-convert", move || {
                        let _ = convert_composer_draft_to_snippet(store, true);
                    })
                    .min_h(px(44.0))
                    .px(px(10.0))
                    .rounded(px(R::SM))
                    .hover(|st| st.bg(P::subtle()))
                    .items_center()
                    .justify_center()
                    .child(
                        ui_row(4.0)
                            .items_center()
                            .child(tide_icon(I::FileCode, 14.0, P::accent()))
                            .child(ui_txt(
                                store.t("composerConvertShort"),
                                13.0,
                                FontWeight::SEMIBOLD,
                                P::accent(),
                            )),
                    )
                },
            );
            let header = ui_row(8.0)
                .w_full()
                .px(px(12.0))
                .pt(move || px(store.viewport_chrome_memo.get().safe_top.max(8.0)))
                .pb(px(8.0))
                .border_b_1()
                .border_color(P::line())
                .justify_between()
                .items_center()
                .child(close_btn)
                .child(
                    text(ch_title)
                        .flex_1()
                        .min_w(px(0.0))
                        .truncate()
                        .text_size(px(14.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(P::ink()),
                )
                .child(view().flex_shrink_0().min_w(px(56.0)).items_end().child(convert_btn));

            let focus_input = input()
                .test_id("composer-mobile-focus-input")
                .element_ref(&focus_ref)
                .multiline(true)
                .auto_correct(true)
                .flex_1()
                .w_full()
                .min_h(px(160.0))
                .px(px(16.0))
                .py(px(12.0))
                .bg(P::transparent())
                .text_size(px(bsz))
                .line_height(px(blh))
                .text_color(P::ink())
                .value(move || store.composer_draft.get())
                .placeholder(move || store.tr("composerMobileFocusTitle"))
                .submit_behavior(|| SubmitBehavior::Newline)
                .on_composition_change(move |c: &Composition| store.composer_composing.set(c.composing))
                .on_change(move |v: &str| {
                    apply_source_draft_update(store, v.to_string(), None);
                });

            let send_btn = crate::attachments::render_composer_send_button_ext(
                "composer-mobile-focus-send",
                store,
                move || can_send_focus.get(),
                is_up_focus,
                is_editing_focus,
                true,
                move || {
                    store.composer_expanded.set(false);
                    send_cb();
                },
            );
            let footer = ui_row(8.0)
                .w_full()
                .px(px(14.0))
                .pt(px(8.0))
                .pb(move || {
                    let kb = keyboard_height().0.max(0.0);
                    let sb = store.viewport_chrome_memo.get().safe_bottom.max(0.0);
                    px(if kb > 0.0 { kb + 8.0 } else { 12.0 + sb })
                })
                .border_t_1()
                .border_color(P::line())
                .bg(P::surface())
                .justify_between()
                .items_center()
                .child(render_quiet_char_counter(
                    store,
                    "composer-mobile-focus-counter",
                    store.composer_draft,
                    true,
                ))
                .child(send_btn);

            let sheet = view()
                .test_id("composer-mobile-focus-sheet")
                .w(move || px(window().width.0.max(320.0)))
                .h(move || px(window().height.0.max(480.0)))
                .bg(P::surface())
                .flex_col()
                .child(header)
                .child(
                    view()
                        .w_full()
                        .px(px(12.0))
                        .pt(px(6.0))
                        .child(render_over_limit_bar(store, true, true, true)),
                )
                .child(focus_input)
                .child(footer);

            overlay()
                .on_cancel(move |_: &()| {
                    store.mark_escape_consumed();
                    store.composer_expanded.set(false);
                })
                .child(sheet)
        },
    );
    fn render_large_paste_banner(s: ClientStore, compact: bool, touch: bool) -> impl IntoElement => dynamic(move || {
        if s.editing_message_id.get().is_some() {
            return view().key("composer-paste-none");
        }
        let Some(pasted) = s.composer_large_paste.get() else { return view().key("composer-paste-none"); };
        if s.composer_draft.with(|d| d.trim().is_empty()) {
            return view().key("composer-paste-none");
        }
        let line_count = pasted.trim().lines().count().max(1);
        let hint_text = s.tr_args("composerLargePasteHint", &[("lines", &line_count.to_string())]);
        let p_conv = pasted;
        let conv_h = [26.0, 36.0][touch as usize];
        let hit_h = [26.0, 44.0][touch as usize];
        let conv_inner = ui_row(5.0).h(px(conv_h)).px(px(9.0)).rounded(px(R::SM))
            .bg(P::surface()).border_1().border_color(P::accent_border())
            .hover(|st| st.bg(P::accent_soft()))
            .child(tide_icon(I::FileCode, 12.5, P::accent()))
            .child(ui_txt(s.t("composerConvertPasteToFile"), 11.0, FontWeight::SEMIBOLD, P::accent()));
        let conv_btn = ui_pressable("composer-convert-paste-btn", move || {
            convert_large_paste_to_attachment(s, p_conv.clone());
        }).flex_shrink_0().min_h(px(hit_h)).items_center().justify_center().child(conv_inner);
        let close_sz = [24.0, 44.0][touch as usize];
        let close_btn = ui_pressable("composer-dismiss-paste-btn", move || s.composer_large_paste.set(None))
            .flex_shrink_0().w(px(close_sz)).h(px(close_sz)).rounded(px(R::XS))
            .hover(|st| st.bg(P::well())).items_center().justify_center()
            .child(tide_icon(I::Close, 13.0, P::ink3()));
        let row = ui_row(8.0).test_id("composer-large-paste-banner").w_full()
            .px(px(12.0)).py(px([6.0, 4.0][touch as usize])).bg(P::accent_soft())
            .justify_between()
            .child(ui_row(6.0).flex_1().min_w(px(0.0))
                .child(view().flex_shrink_0().child(tide_icon(I::FileCode, 14.0, P::accent())))
                .child(text(hint_text).flex_1().min_w(px(0.0)).truncate().text_size(px(12.0)).text_color(P::ink())))
            .child(ui_row(4.0).flex_shrink_0().child(conv_btn).child(close_btn));
        if compact {
            row.key("composer-paste-banner").mb(px(7.0)).rounded(px(R::MD)).border_1().border_color(P::accent_border())
        } else {
            row.key("composer-paste-banner").border_b_1().border_color(P::accent_border())
        }
    });
    pub fn source_slash_query_at_caret(draft: &str, sel: (usize, usize)) -> Option<(usize, usize, String)> => {
        if sel.0 != sel.1 {
            return None;
        }
        let caret_b = utf16_to_byte_offset(draft, sel.1).min(draft.len());
        let before = &draft[..caret_b];
        let line_start = before.rfind('\n').map_or(0, |i| i + 1);
        let line = &before[line_start..];
        let q = line.strip_prefix('/')?;
        if q.contains('/') || q.chars().any(char::is_whitespace) || q.chars().count() > 24 {
            return None;
        }
        Some((line_start, caret_b, q.to_lowercase()))
    };
    #[allow(clippy::too_many_arguments)]
    fn render_source_mode_editor(
        store: ClientStore, iref: ElementRef, is_compact: bool, body_size: f32, body_lh: f32,
        slash_open: Signal<bool>, slash_sel: LinkedSignal<usize>, slash_dis: Signal<Option<usize>>,
        ment_open: Signal<bool>, ment_sel: LinkedSignal<usize>, ment_dis: Signal<Option<usize>>,
    ) -> View => {
        let rk = iref;
        let focused = signal(false);
        cleanup(move || {
            let _ = store.composer_composing.try_set(false);
        });
        let pending_paste_tbl: Stored<Option<PendingSourcePaste>> = stored(None);
        let last_native_sel: Stored<(usize, usize)> = stored(store.composer_selection.get_untracked());
        let controlled_sel: Signal<(u32, u32)> = signal({
            let (a, b) = store.composer_selection.get_untracked();
            (a as u32, b as u32)
        });
        effect(move || {
            let sel = store.composer_selection.get();
            if sel != last_native_sel.get() {
                last_native_sel.replace(sel);
                controlled_sel.set((sel.0 as u32, sel.1 as u32));
            }
        });
        let action_seq = signal(store.composer_editor_action_seq.get_untracked());
        effect(move || {
            if let Some((seq, act)) = store.composer_editor_action.get()
                && seq != action_seq.get_untracked()
            {
                action_seq.set(seq);
                if matches!(act, ComposerEditorAction::Focus) {
                    rk.focus();
                }
            }
        });

        let ph = move || {
            store.active_channel_meta_memo.with(|m| m.as_ref().map(|ch| {
                store.tr_args(if ch.kind == "dm" { "nshComposerPlaceholderDm" } else { "nshComposerPlaceholderChannel" }, &[("name", &ch.name)])
            })).unwrap_or_else(|| store.tr_args("nshComposerPlaceholderChannel", &[("name", store.t("authAmbientChannelName"))]))
        };
        let key_opts = KeyOptions { when: When::Always, for_focus: true, ..Default::default() };

        // Popup navigation keybindings: mounted ONLY while source input is focused, not IME-composing,
        // and either `/` slash menu or `@` mention popup is active (disposed immediately when closed).
        let popup_keys = when(
            move || focused.get() && !store.composer_composing.get() && (slash_open.get() || ment_open.get()),
            move || {
                on_key_with("down", KeyOptions { repeat: true, ..key_opts }, move |_| {
                    let sel = store.composer_selection.get_untracked();
                    if slash_open.get_untracked() {
                        let q = store.composer_draft.with_untracked(|d| source_slash_query_at_caret(d, sel).map(|(_, _, q)| q).unwrap_or_default());
                        let ch = collect_slash_nav_items(store, &q);
                        if !ch.is_empty() { slash_sel.set(wrap_idx(slash_sel.get_untracked(), ch.len(), 1)); }
                    } else if ment_open.get_untracked() {
                        let q = store.mention_picker_query.get_untracked();
                        let online_only = store.mention_picker_online_only.get_untracked();
                        let ch = crate::mention_picker::collect_mention_results(store, &q, online_only).choices_only();
                        if !ch.is_empty() { ment_sel.set(wrap_idx(ment_sel.get_untracked(), ch.len(), 1)); }
                    }
                });
                on_key_with("up", KeyOptions { repeat: true, ..key_opts }, move |_| {
                    let sel = store.composer_selection.get_untracked();
                    if slash_open.get_untracked() {
                        let q = store.composer_draft.with_untracked(|d| source_slash_query_at_caret(d, sel).map(|(_, _, q)| q).unwrap_or_default());
                        let ch = collect_slash_nav_items(store, &q);
                        if !ch.is_empty() { slash_sel.set(wrap_idx(slash_sel.get_untracked(), ch.len(), -1)); }
                    } else if ment_open.get_untracked() {
                        let q = store.mention_picker_query.get_untracked();
                        let online_only = store.mention_picker_online_only.get_untracked();
                        let ch = crate::mention_picker::collect_mention_results(store, &q, online_only).choices_only();
                        if !ch.is_empty() { ment_sel.set(wrap_idx(ment_sel.get_untracked(), ch.len(), -1)); }
                    }
                });
                let confirm_popup = move || {
                    let sel = store.composer_selection.get_untracked();
                    if slash_open.get_untracked() {
                        let q = store.composer_draft.with_untracked(|d| source_slash_query_at_caret(d, sel).map(|(_, _, q)| q).unwrap_or_default());
                        let ch = collect_slash_nav_items(store, &q);
                        if !ch.is_empty() {
                            let chosen = ch[slash_sel.get_untracked().min(ch.len() - 1)].clone();
                            slash_dis.set(None);
                            slash_sel.set(0);
                            slash_open.set(false);
                            match chosen {
                                SlashNavItem::Builtin(sp) => apply_source_slash_block(store, sp.kind),
                                SlashNavItem::Custom(cc) => apply_source_custom_slash(store, &cc.command),
                            }
                        }
                    } else if ment_open.get_untracked() {
                        let q = store.mention_picker_query.get_untracked();
                        let online_only = store.mention_picker_online_only.get_untracked();
                        let ch = crate::mention_picker::collect_mention_results(store, &q, online_only).choices_only();
                        if !ch.is_empty() {
                            let idx = ment_sel.get_untracked().min(ch.len() - 1);
                            ment_sel.set(0);
                            ment_dis.set(None);
                            store.composer_mention_manual_open.set(false);
                            store.mention_picker_query.set(String::new());
                            store.mention_picker_online_only.set(false);
                            apply_mention_choice(store, &ch[idx]);
                        }
                    }
                };
                on_key_with("enter", key_opts, move |_| confirm_popup());
                on_key_with("tab", key_opts, move |_| confirm_popup());
                view()
            },
        );

        // Formatting, Preview, and Mod+Enter send shortcuts while source input is focused
        let focus_keys = when(
            move || focused.get() && !store.composer_composing.get(),
            move || {
                on_key_with("mod+b", key_opts, move |_| apply_composer_markdown_mode(store, MarkdownMode::Bold));
                on_key_with("mod+i", key_opts, move |_| apply_composer_markdown_mode(store, MarkdownMode::Italic));
                on_key_with("mod+alt+c", key_opts, move |_| apply_composer_markdown_mode(store, MarkdownMode::Code));
                on_key_with("mod+e", key_opts, move |_| apply_composer_markdown_mode(store, MarkdownMode::Code));
                on_key_with("mod+alt+k", key_opts, move |_| open_insert_link_dialog(store));
                on_key_with("shift+mod+u", key_opts, move |_| open_insert_link_dialog(store));
                on_key_with("shift+alt+x", key_opts, move |_| apply_composer_markdown_mode(store, MarkdownMode::Strike));
                on_key_with("shift+alt+9", key_opts, move |_| apply_composer_markdown_mode(store, MarkdownMode::Quote));
                on_key_with("shift+alt+8", key_opts, move |_| apply_composer_markdown_mode(store, MarkdownMode::Ul));
                on_key_with("shift+alt+7", key_opts, move |_| apply_composer_markdown_mode(store, MarkdownMode::Ol));
                on_key_with("shift+mod+p", key_opts, move |_| {
                    rk.commit_composition();
                    store.composer_composing.set(false);
                    store.composer_preview_mode.set(!store.composer_preview_mode.get_untracked());
                });
                on_key_with("ctrl+alt+p", key_opts, move |_| {
                    rk.commit_composition();
                    store.composer_composing.set(false);
                    store.composer_preview_mode.set(!store.composer_preview_mode.get_untracked());
                });
                if !is_compact {
                    on_key_with("mod+enter", key_opts, move |_| {
                        if !store.composer_composing.get_untracked() {
                            rk.commit_composition();
                            store.composer_composing.set(false);
                            let _ = store.try_send_composer(false);
                        }
                    });
                }
                view()
            },
        );

        // Escape dismisses popups / emoji / editing / reply only when applicable
        let esc_keys = when(
            move || {
                focused.get()
                    && !store.composer_composing.get()
                    && (slash_open.get()
                        || ment_open.get()
                        || store.composer_emoji_open.get()
                        || store.editing_message_id.get().is_some()
                        || store.active_reply_target().is_some())
            },
            move || {
                on_key_with("escape", key_opts, move |_| {
                    let sel = store.composer_selection.get_untracked();
                    if slash_open.get_untracked() {
                        if let Some((sp, _, _)) = store.composer_draft.with_untracked(|d| source_slash_query_at_caret(d, sel)) {
                            slash_dis.set(Some(sp));
                        }
                        slash_open.set(false);
                        store.mark_escape_consumed();
                    } else if ment_open.get_untracked() {
                        if let Some((ap, _, _)) = store.composer_draft.with_untracked(|d| active_mention_query_at_caret(d, sel)) {
                            ment_dis.set(Some(ap));
                        }
                        store.composer_mention_manual_open.set(false);
                        store.mention_picker_query.set(String::new());
                        store.mention_picker_online_only.set(false);
                        store.mark_escape_consumed();
                    } else if store.composer_emoji_open.get_untracked() {
                        store.composer_emoji_open.set(false);
                        store.mark_escape_consumed();
                    } else if store.editing_message_id.get_untracked().is_some() {
                        cancel_editing_in_composer(store);
                        store.mark_escape_consumed();
                    } else if store.active_reply_target().is_some() {
                        store.clear_reply_target(None);
                        store.mark_escape_consumed();
                    }
                });
                view()
            },
        );

        // Quick-edit last own message when pressing ArrowUp in an empty desktop source composer
        let quick_edit_up = when(
            move || {
                !is_compact
                    && focused.get()
                    && !store.composer_composing.get()
                    && !slash_open.get()
                    && !ment_open.get()
                    && !store.composer_emoji_open.get()
                    && store.editing_message_id.get().is_none()
                    && store.inline_editing_message_id.get().is_none()
                    && store.overlay.get().is_none()
                    && store.active_reply_target().is_none()
                    && store.composer_draft.with(String::is_empty)
                    && store.pending_attachments.with(Vec::is_empty)
                    && !crate::media_staging::has_stashed_media_for_scope(store, ComposerScope::Main)
            },
            move || {
                on_key_with("up", key_opts, move |_| {
                    if store.composer_draft.with_untracked(String::is_empty)
                        && store.pending_attachments.with_untracked(Vec::is_empty)
                        && crate::media_staging::stashed_media_count_untracked(
                            store,
                            ComposerScope::Main,
                        ) == 0
                        && store.editing_message_id.get_untracked().is_none()
                        && store.inline_editing_message_id.get_untracked().is_none()
                        && store.overlay.with_untracked(Option::is_none)
                    {
                        let _ = store.start_edit_last_own_message();
                    }
                });
                view()
            },
        );

        let ed = input()
            .test_id("composer-source-input")
            .element_ref(&iref)
            .multiline(true)
            .auto_correct(false)
            .w_full()
            .min_h(move || {
                if !is_compact && store.composer_expanded.get() {
                    px(190.0)
                } else {
                    px([44.0, 34.0][is_compact as usize])
                }
            })
            .max_h(move || {
                if !is_compact && store.composer_expanded.get() {
                    let wh = window().height.0;
                    let h = if wh > 0.0 { (wh * 0.44).clamp(240.0, 420.0) } else { 320.0 };
                    px(h)
                } else {
                    px([220.0, 148.0][is_compact as usize])
                }
            })
            .bg(P::transparent()).font_family(TideFontFamilies::MONO)
            .text_size(px((body_size - 0.5).max(13.0))).line_height(px(body_lh)).text_color(P::ink())
            .paste_max_size(move || store.effective_max_upload_bytes())
            .value(move || store.composer_draft.get())
            .selected_range(move || controlled_sel.get())
            .placeholder(ph)
            .submit_behavior(move || {
                if !is_compact && store.enter_to_send.get() && !slash_open.get() && !ment_open.get() {
                    SubmitBehavior::Submit
                } else {
                    SubmitBehavior::Newline
                }
            })
            .on_focus(move |_: &()| focused.set(true))
            .on_blur(move |_: &()| focused.set(false))
            .on_submit(move |_: &str| {
                if !is_compact
                    && !store.composer_composing.get_untracked()
                    && !slash_open.get_untracked()
                    && !ment_open.get_untracked()
                    && store.enter_to_send.get_untracked()
                {
                    rk.commit_composition();
                    store.composer_composing.set(false);
                    let _ = store.try_send_composer(false);
                }
            })
            .on_composition_change(move |c: &Composition| store.composer_composing.set(c.composing))
            .on_selection_change(move |sel: &Selection| {
                let ns = (sel.start as usize, sel.end as usize);
                last_native_sel.replace(ns);
                let (txt, clear_slash, clear_ment) = store.composer_draft.with_untracked(|d| {
                    let (a, b) = (utf16_to_byte_offset(d, ns.0.min(ns.1)), utf16_to_byte_offset(d, ns.0.max(ns.1)));
                    let txt = if a < b && b <= d.len() { d[a..b].to_string() } else { String::new() };
                    let cs = slash_dis.get_untracked().is_some() && source_slash_query_at_caret(d, ns).is_none();
                    let cm = ment_dis.get_untracked().is_some() && active_mention_query_at_caret(d, ns).is_none();
                    (txt, cs, cm)
                });
                batch(|| {
                    if store.composer_selection.get_untracked() != ns { store.composer_selection.set(ns); }
                    if store.composer_selected_text.with_untracked(|cur| cur != &txt) { store.composer_selected_text.set(txt); }
                    if clear_slash { slash_dis.set(None); }
                    if clear_ment { ment_dis.set(None); }
                });
            })
            .on_change(move |v: &str| {
                // Apply deferred smart URL wrap or TSV/CSV table conversion at the exact paste offset
                let (next, paste_sel) = if let Some(pending) = pending_paste_tbl.with(Option::take) {
                    apply_pending_source_paste(v, pending)
                } else {
                    (v.to_string(), None)
                };
                let is_empty = next.trim().is_empty();
                let eff_sel = paste_sel.unwrap_or_else(|| store.composer_selection.get_untracked());
                let clear_slash = slash_dis.get_untracked().is_some()
                    && source_slash_query_at_caret(&next, eff_sel).is_none();
                let clear_ment = ment_dis.get_untracked().is_some()
                    && active_mention_query_at_caret(&next, eff_sel).is_none();
                apply_source_draft_update(store, next, paste_sel);
                if clear_slash { slash_dis.set(None); }
                if clear_ment { ment_dis.set(None); }
                if is_empty && store.composer_large_paste.with_untracked(Option::is_some) {
                    store.composer_large_paste.set(None);
                }
                if !is_empty { crate::live_api::send_typing_throttled(store); }
            })
            .on_paste(move |ev: &PasteEvent| {
                let pasted: Vec<PastedAttachmentInput<'_>> = ev
                    .files
                    .iter()
                    .map(|f| PastedAttachmentInput {
                        name: &f.name,
                        mime: &f.mime,
                        data: &f.data,
                    })
                    .collect();
                let too_large: Vec<(String, Option<u64>)> = ev
                    .too_large
                    .iter()
                    .map(|f| (f.name.clone(), (f.len > 0).then_some(f.len)))
                    .collect();
                handle_pasted_attachments_with_too_large(
                    store,
                    ComposerScope::Main,
                    &pasted,
                    &ev.uris,
                    &too_large,
                );
                let sel = store.composer_selection.get_untracked();
                let cur = store.composer_draft.get_untracked();
                if let Some(url_paste) = prepare_source_url_wrap_paste(&cur, sel, &ev.text) {
                    pending_paste_tbl.replace(Some(url_paste));
                } else if store.editing_message_id.get_untracked().is_none()
                    && ev.text.chars().count() > store.effective_max_message_chars_untracked()
                {
                    let max_bytes = store.effective_max_upload_bytes_untracked();
                    if convert_text_to_snippet_attachment_inner(
                        store,
                        ev.text.clone(),
                        SnippetDraftAction::KeepUntouched,
                        true,
                        max_bytes,
                    ) {
                        pending_paste_tbl.replace(Some(PendingSourcePaste {
                            start_u16: sel.0.min(sel.1),
                            raw_pasted: ev.text.clone(),
                            replacement: String::new(),
                        }));
                    }
                } else if store.editing_message_id.get_untracked().is_none()
                    && oarchat_markdown::should_suggest_code_attachment(&ev.text)
                {
                    store.composer_large_paste.set(Some(ev.text.clone()));
                } else if let Some(tbl_paste) = prepare_source_table_paste(sel, &ev.text) {
                    pending_paste_tbl.replace(Some(tbl_paste));
                }
            });
        view().w_full().child(popup_keys).child(focus_keys).child(esc_keys).child(quick_edit_up).child(ed)
    };
    fn render_attachment_tray(s: ClientStore, compact: bool, touch: bool) -> impl IntoElement => {
        crate::attachments::render_composer_attachment_tray(
            s,
            ComposerScope::Main,
            compact,
            touch,
            !compact,
            compact,
        )
    };
    #[allow(clippy::too_many_arguments)]
    fn render_slash_popup(
        s: ClientStore, h: ComposerRichHandle, anchor: ElementRef, p: ViewportProfile,
        compact: bool, touch: bool, open: Signal<bool>, manual_open: Signal<bool>, q_sig: Signal<String>,
        sel_idx: LinkedSignal<usize>, dis_at: Signal<Option<usize>>,
    ) -> impl IntoElement => when(move || open.get(), move || {
        let (h1, h2, h3) = (h.clone(), h.clone(), h.clone());
        let mw = if compact { (p.width - 24.0).clamp(220.0, 290.0) } else { 272.0 };
        overlay().anchor(&anchor).placement(Placement::Top).align(Align::Start).offset(Points(8.0)).margin(Points(8.0))
            .on_press_outside(move |_: &Point<Points>| {
                let sp = if s.markdown_source_mode.get_untracked() {
                    let sel = s.composer_selection.get_untracked();
                    s.composer_draft.with_untracked(|d| source_slash_query_at_caret(d, sel).map(|(p, _, _)| p))
                } else {
                    h1.active_slash_query_at_caret().map(|(p, _, _)| p)
                };
                if let Some(sp) = sp { dis_at.set(Some(sp)); }
                manual_open.set(false);
                open.set(false);
            })
            .on_cancel(move |_: &()| {
                s.mark_escape_consumed();
                let sp = if s.markdown_source_mode.get_untracked() {
                    let sel = s.composer_selection.get_untracked();
                    s.composer_draft.with_untracked(|d| source_slash_query_at_caret(d, sel).map(|(p, _, _)| p))
                } else {
                    h2.active_slash_query_at_caret().map(|(p, _, _)| p)
                };
                if let Some(sp) = sp { dis_at.set(Some(sp)); }
                manual_open.set(false);
                open.set(false);
            })
            .child(dynamic(move || {
                let (q, _) = (q_sig.get(), s.locale.get());
                let (items, rh) = (collect_slash_nav_items(s, &q), h3.clone());
                let mut inner = ui_col(2.0).w_full();
                let mut wrote_cmd_hdr = false;
                let mut wrote_fmt_hdr = false;
                for (idx, item) in items.into_iter().enumerate() {
                    match item {
                        SlashNavItem::Builtin(sp) => {
                            if is_slash_action_kind(sp.kind) && !wrote_cmd_hdr {
                                wrote_cmd_hdr = true;
                                inner = inner.child(
                                    view().key("slash-grp-cmd").w_full().px(px(10.0)).py(px(4.0))
                                        .child(ui_txt(s.t("slashGroupCommands"), 11.0, FontWeight::SEMIBOLD, P::ink4())),
                                );
                            } else if !is_slash_action_kind(sp.kind) && !wrote_fmt_hdr {
                                wrote_fmt_hdr = true;
                                inner = inner.child(
                                    view().key("slash-grp-fmt").w_full().px(px(10.0)).pt(px(8.0)).pb(px(4.0))
                                        .child(ui_txt(s.t("slashGroupFormatting"), 11.0, FontWeight::SEMIBOLD, P::ink4())),
                                );
                            }
                            let (kind, ph) = (sp.kind, rh.clone());
                            let badge = view().flex_shrink_0().w(px(28.0)).h(px(28.0)).rounded(px(7.0))
                                .bg(move || [P::subtle(), P::surface()][(sel_idx.get() == idx) as usize])
                                .border_1().border_color(move || [P::line(), P::line_strong()][(sel_idx.get() == idx) as usize])
                                .items_center().justify_center()
                                .child(tide_icon(sp.icon, 14.5, move || [P::ink2(), P::accent()][(sel_idx.get() == idx) as usize]));
                            let hint = view().flex_shrink_0().px(px(5.0)).py(px(2.0)).rounded(px(5.0)).bg(P::subtle())
                                .child(ui_txt(sp.hint, 11.0, FontWeight::MEDIUM, P::ink4()).font_family(TideFontFamilies::MONO));
                            let info = ui_col(1.0).flex_1().min_w(px(0.0))
                                .child(ui_txt(s.t(sp.tk), 13.0, FontWeight::SEMIBOLD, P::ink()).truncate())
                                .child(text(s.t(sp.dk)).truncate().text_size(px(11.0)).text_color(P::ink3()));
                            inner = inner.child(ui_pressable(sp.id, move || {
                                dis_at.set(None);
                                sel_idx.set(0);
                                manual_open.set(false);
                                open.set(false);
                                s.trigger_haptic(nsh_core::Haptic::Selection);
                                if s.markdown_source_mode.get_untracked() {
                                    apply_source_slash_block(s, kind);
                                } else {
                                    ph.apply_block(kind, s);
                                }
                            }).key(sp.id).w_full().min_h(px([38.0, 44.0][touch as usize])).px(px(8.0)).py(px(6.0)).rounded(px(8.0))
                              .bg(move || [P::transparent(), P::subtle()][(sel_idx.get() == idx) as usize])
                              .hover(|st| st.bg(P::subtle())).flex_row().items_center().gap(px(10.0))
                              .on_mouse_enter(move |_: &MouseEvent| sel_idx.set(idx))
                              .child(badge).child(info).child(hint));
                        }
                        SlashNavItem::Custom(cc) => {
                            if !wrote_cmd_hdr {
                                wrote_cmd_hdr = true;
                                inner = inner.child(
                                    view().key("slash-grp-cmd").w_full().px(px(10.0)).py(px(4.0))
                                        .child(ui_txt(s.t("slashGroupCommands"), 11.0, FontWeight::SEMIBOLD, P::ink4())),
                                );
                            }
                            let cmd_name = cc.command.clone();
                            let cmd_hint = format!("/{cmd_name}");
                            let cmd_desc = if cc.description.trim().is_empty() {
                                cc.usage_hint.clone()
                            } else {
                                cc.description.clone()
                            };
                            let ph_c = rh.clone();
                            let cid_key = format!("slash-custom-{}", cc.id);
                            let badge = view().flex_shrink_0().w(px(28.0)).h(px(28.0)).rounded(px(7.0))
                                .bg(move || [P::accent_soft(), P::surface()][(sel_idx.get() == idx) as usize])
                                .border_1().border_color(move || [P::accent_border(), P::selection_border()][(sel_idx.get() == idx) as usize])
                                .items_center().justify_center()
                                .child(tide_icon(I::Code, 14.0, P::accent()));
                            let hint = view().flex_shrink_0().px(px(5.0)).py(px(2.0)).rounded(px(5.0)).bg(P::subtle())
                                .child(ui_txt(s.t("slashCommandCustomTag"), 11.0, FontWeight::SEMIBOLD, P::accent()));
                            let info = ui_col(1.0).flex_1().min_w(px(0.0))
                                .child(ui_txt(cmd_hint, 13.0, FontWeight::SEMIBOLD, P::ink()).font_family(TideFontFamilies::MONO).truncate())
                                .child(text(cmd_desc).truncate().text_size(px(11.0)).text_color(P::ink3()));
                            let insert_txt = format!("/{cmd_name} ");
                            inner = inner.child(
                                ui_pressable(&cid_key, move || {
                                    dis_at.set(None);
                                    sel_idx.set(0);
                                    manual_open.set(false);
                                    open.set(false);
                                    s.trigger_haptic(nsh_core::Haptic::Selection);
                                    if s.markdown_source_mode.get_untracked() {
                                        apply_source_custom_slash(s, &cmd_name);
                                    } else {
                                        ph_c.replace_slash_query_with_text(&insert_txt, s);
                                    }
                                })
                                .key(cid_key)
                                .w_full()
                                .min_h(px([38.0, 44.0][touch as usize]))
                                .px(px(8.0)).py(px(6.0)).rounded(px(8.0))
                                .bg(move || [P::transparent(), P::subtle()][(sel_idx.get() == idx) as usize])
                                .hover(|st| st.bg(P::subtle()))
                                .flex_row().items_center().gap(px(10.0))
                                .on_mouse_enter(move |_: &MouseEvent| sel_idx.set(idx))
                                .child(badge).child(info).child(hint),
                            );
                        }
                    }
                }
                scroll()
                    .bounces(false)
                    .oarchat_vertical_scroll(false)
                    .test_id("composer-slash-menu")
                    .w(px(mw))
                    .max_h(px(340.0))
                    .p(px(6.0))
                    .rounded(px(12.0))
                    .bg(P::menu_surface())
                    .border_1()
                    .border_color(P::menu_border())
                    .shadow_lg()
                    .child(inner)
            }))
    });
    #[allow(clippy::too_many_arguments)]
    fn render_mention_popup(
        s: ClientStore, anchor: ElementRef, p: ViewportProfile, compact: bool,
        open: Signal<bool>, inline_memo: Memo<Option<(usize, String)>>,
        sel_idx: LinkedSignal<usize>, dis_at: Signal<Option<usize>>,
    ) -> impl IntoElement => when(move || open.get(), move || {
        let dismiss = move || {
            if let Some((ap, _)) = inline_memo.get_untracked() {
                dis_at.set(Some(ap));
            }
            batch(|| {
                s.composer_mention_manual_open.set(false);
                s.mention_picker_query.set(String::new());
                s.mention_picker_online_only.set(false);
            });
        };
        if compact {
            let strip_memo = computed(move || {
                let (_, q) = inline_memo.get()?;
                let res = crate::mention_picker::collect_mention_results(s, &q, false);
                (!res.is_empty()).then_some((q, res))
            });
            let pick_cb = std::rc::Rc::new(move |ch: &MentionChoice| {
                sel_idx.set(0);
                dis_at.set(None);
                s.composer_mention_manual_open.set(false);
                s.mention_picker_query.set(String::new());
                s.mention_picker_online_only.set(false);
                apply_mention_choice(s, ch);
            });
            let expand_cb = std::rc::Rc::new(move |q: String| {
                dis_at.set(None);
                crate::mention_picker::open_mobile_mention_sheet(s, false, q);
            });
            return overlay().anchor(&anchor).placement(Placement::Top).align(Align::Start).offset(Points(6.0)).margin(Points(8.0))
                .on_press_outside(move |_: &Point<Points>| dismiss())
                .on_cancel(move |_: &()| {
                    s.mark_escape_consumed();
                    dismiss();
                })
                .child(crate::mention_picker::mobile_inline_mention_strip(
                    s,
                    p,
                    crate::mention_picker::DesktopMentionIds::MAIN,
                    strip_memo,
                    false,
                    pick_cb,
                    expand_cb,
                ));
        }
        let pick_cb = std::rc::Rc::new(move |ch: &MentionChoice| {
            sel_idx.set(0);
            dis_at.set(None);
            batch(|| {
                s.composer_mention_manual_open.set(false);
                s.mention_picker_query.set(String::new());
                s.mention_picker_online_only.set(false);
            });
            apply_mention_choice(s, ch);
        });
        let dismiss_cb = std::rc::Rc::new(dismiss);
        overlay().anchor(&anchor).placement(Placement::Top).align(Align::Start).offset(Points(6.0)).margin(Points(8.0))
            .on_press_outside(move |_: &Point<Points>| dismiss())
            .on_cancel(move |_: &()| {
                s.mark_escape_consumed();
                dismiss();
            })
            .child(crate::mention_picker::desktop_mention_popover_surface(
                s,
                p,
                crate::mention_picker::DesktopMentionIds::MAIN,
                false,
                s.mention_picker_query,
                s.mention_picker_online_only,
                sel_idx,
                pick_cb,
                dismiss_cb,
            ))
    });
    fn render_preview_canvas(s: ClientStore, compact: bool, body_sz: f32, body_lh: f32) -> View => {
        #[cfg(target_arch = "wasm32")]
        const WASM_PREVIEW_MAX_BYTES: usize = 32 * 1024;
        let parsed_sig: Signal<Option<Arc<oarchat_markdown::ParsedMessageContent>>> = signal(None);
        let p_gen: Stored<u64> = stored(0);
        effect(move || {
            let draft = s.composer_draft.get();
            let cg = p_gen.with(|g| { *g = g.wrapping_add(1); *g });
            if draft.trim().is_empty() { parsed_sig.set(None); return; }
            let cache_key = ClientStore::markdown_content_key(&draft);
            if let Some(hit) = s.parsed_markdown_cache.get_untracked(&cache_key) {
                parsed_sig.set(Some(hit.content));
                return;
            }
            let first = parsed_sig.with_untracked(Option::is_none);
            drop(nsh_core::prelude::spawn(async move {
                if !first {
                    nsh_core::prelude::timer(std::time::Duration::from_millis(120)).await;
                    if p_gen.try_with(|g| *g == cg) != Some(true) { return; }
                } else {
                    #[cfg(target_arch = "wasm32")]
                    {
                        nsh_core::prelude::next_frame().await;
                        if p_gen.try_with(|g| *g == cg) != Some(true) { return; }
                    }
                }
                #[cfg(not(target_arch = "wasm32"))]
                let (parsed, urls, cacheable) = blocking(move || {
                    let doc = Arc::new(oarchat_markdown::parse_message(&draft));
                    let urls = Arc::new(crate::link_preview::extract_preview_urls(
                        &draft,
                        crate::link_preview::MAX_MESSAGE_LINK_PREVIEWS,
                    ));
                    (doc, urls)
                })
                .await
                .map_or((None, Arc::new(Vec::new()), false), |(d, u)| (Some(d), u, true));
                #[cfg(target_arch = "wasm32")]
                let (parsed, urls, cacheable) = if draft.len() > WASM_PREVIEW_MAX_BYTES {
                    let mut cut = WASM_PREVIEW_MAX_BYTES;
                    while cut > 0 && !draft.is_char_boundary(cut) {
                        cut -= 1;
                    }
                    let slice = &draft[..cut];
                    (Some(Arc::new(oarchat_markdown::parse_message(slice))), Arc::new(Vec::new()), false)
                } else {
                    let doc = Arc::new(oarchat_markdown::parse_message(&draft));
                    let urls = Arc::new(crate::link_preview::extract_preview_urls(
                        &draft,
                        crate::link_preview::MAX_MESSAGE_LINK_PREVIEWS,
                    ));
                    (Some(doc), urls, true)
                };
                if p_gen.try_with(|g| *g == cg) == Some(true) && let Some(doc) = parsed {
                    if cacheable {
                        s.insert_parsed_markdown_batch(vec![(
                            cache_key,
                            crate::state::CachedMarkdownEntry {
                                content: doc.clone(),
                                preview_urls: urls,
                            },
                        )]);
                    }
                    parsed_sig.try_set(Some(doc));
                }
            }));
        });
        let mh = [220.0, 148.0][compact as usize];
        view().test_id("composer-markdown-preview").w_full().min_h(px([44.0, 34.0][compact as usize])).max_h(px(mh))
            .child(scroll().max_h(px(mh)).bounces(false).oarchat_vertical_scroll(false).child(dynamic(move || {
                if let Some(p) = parsed_sig.get() {
                    let has_at = s.composer_draft.with_untracked(|d| d.contains('@'));
                    crate::message_stream::render_markdown_blocks(s, Uuid::nil(), &p.blocks, body_sz, body_lh, has_at)
                } else if s.composer_draft.with(|d| d.trim().is_empty()) {
                    view().py(px(4.0)).child(text(s.t("showPreview")).text_size(px(body_sz)).line_height(px(body_lh)).text_color(P::ink4()))
                } else {
                    view().child(text(s.composer_draft.get_untracked()).text_size(px(body_sz)).line_height(px(body_lh)).text_color(P::ink()))
                }
            })))
    };
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn ingest_local_file_uris(
        s: ClientStore,
        scope: ComposerScope,
        uris_with_mimes: &[(String, String)],
    ) => {
        use crate::live_api_ext::AttachmentUploadTarget;
        use crate::state::{
            RejectedUploadFile, UploadQuotaBlockReason as QReason, UploadQuotaSource as QSource,
        };
        let Some(target) = AttachmentUploadTarget::capture_for_scope(s, scope) else { return };
        let resolved: Vec<(String, String)> = uris_with_mimes
            .iter()
            .filter_map(|(u, m)| {
                let p = decode_file_uri_to_path(u)?;
                let ps = p.to_str()?.to_string();
                Some((ps, m.clone()))
            })
            .take(crate::state::MAX_ATTACHMENTS_PER_MSG)
            .collect();
        if resolved.is_empty() {
            return;
        }
        let max_bytes = s.effective_max_upload_bytes_untracked();
        let quota_snap = s.workspace_storage_quota_snapshot_untracked();
        if quota_snap.as_ref().is_some_and(|q| q.is_frozen) {
            s.present_upload_quota_blocked(
                QSource::ChatAttachment,
                QReason::WorkspaceFrozen,
                Vec::new(),
                0,
                max_bytes,
                None,
            );
            return;
        }
        enum LocalStatCheck {
            Valid { path: String, mime: String, size: u64 },
            Empty { name: String },
            Directory { name: String },
            TooLarge { name: String, size: u64 },
            ReadFailed,
        }
        crate::live_api::spawn_app(async move {
            let checks = blocking(move || {
                resolved
                    .into_iter()
                    .map(|(raw_path, mime)| {
                        let p = std::path::PathBuf::from(&raw_path);
                        if !is_safe_local_file_path(&p) {
                            return LocalStatCheck::ReadFailed;
                        }
                        let nm = p
                            .file_name()
                            .and_then(|n| n.to_str())
                            .unwrap_or("attachment.bin")
                            .to_string();
                        let Ok(meta) = std::fs::metadata(&p) else {
                            return LocalStatCheck::ReadFailed;
                        };
                        let ext = crate::attachments::file_extension_lower(&nm);
                        if meta.is_dir() || APPLE_PACKAGE_EXTS.contains(&ext.as_str()) {
                            return LocalStatCheck::Directory { name: nm };
                        }
                        if !meta.is_file() {
                            return LocalStatCheck::ReadFailed;
                        }
                        let sz = meta.len();
                        if sz == 0 {
                            return LocalStatCheck::Empty { name: nm };
                        }
                        if sz > max_bytes {
                            return LocalStatCheck::TooLarge { name: nm, size: sz };
                        }
                        LocalStatCheck::Valid {
                            path: raw_path,
                            mime,
                            size: sz,
                        }
                    })
                    .collect::<Vec<_>>()
            })
            .await
            .unwrap_or_default();
            let in_edit_now = match scope {
                ComposerScope::Main => s.editing_message_id.get_untracked().is_some(),
                ComposerScope::Thread => s.thread_editing_message_id.get_untracked().is_some(),
            };
            if in_edit_now || !target.matches_store(s) {
                return;
            }
            let live_snap = s.workspace_storage_quota_snapshot_untracked();
            let mut rem_storage = live_snap
                .as_ref()
                .filter(|q| q.quota_bytes > 0)
                .map(|q| q.remaining_bytes);
            let mut valid_paths: Vec<(String, String)> = Vec::new();
            let mut quota_rejected: Vec<RejectedUploadFile> = Vec::new();
            let mut storage_required = 0u64;
            for item in checks {
                match item {
                    LocalStatCheck::Valid { path, mime, size } => {
                        if let Some(ref mut rem) = rem_storage {
                            if size > *rem {
                                let nm = std::path::Path::new(&path)
                                    .file_name()
                                    .and_then(|n| n.to_str())
                                    .unwrap_or("attachment.bin")
                                    .to_string();
                                storage_required = storage_required.saturating_add(size);
                                quota_rejected.push(RejectedUploadFile {
                                    name: nm,
                                    size_bytes: Some(size),
                                    reason: QReason::WorkspaceStorageExceeded,
                                });
                                continue;
                            }
                            *rem = rem.saturating_sub(size);
                        }
                        valid_paths.push((path, mime));
                    }
                    LocalStatCheck::TooLarge { name, size } => {
                        quota_rejected.push(RejectedUploadFile {
                            name,
                            size_bytes: Some(size),
                            reason: QReason::SingleFileLimitExceeded,
                        });
                    }
                    LocalStatCheck::Empty { name } => {
                        s.show_toast(
                            s.tr_args("uploadIssueEmptyNamed", &[("name", name.trim())]),
                            OpsToastTone::Error,
                        );
                    }
                    LocalStatCheck::Directory { name } => {
                        s.show_toast(
                            s.tr_args(
                                "uploadIssueDirectoryUnsupportedNamed",
                                &[("name", name.trim())],
                            ),
                            OpsToastTone::Error,
                        );
                    }
                    LocalStatCheck::ReadFailed => {
                        s.show_toast(s.tr("errFileReadFailed"), OpsToastTone::Error);
                    }
                }
            }
            if !valid_paths.is_empty() {
                if !quota_rejected.is_empty() {
                    let lim = crate::billing_view::format_upload_limit_label(max_bytes as i64);
                    let first = &quota_rejected[0];
                    let msg = match first.reason {
                        QReason::WorkspaceStorageExceeded => oarchat_i18n::api_error_text::api_error_text(
                            s.locale.get_untracked(),
                            "storage_quota_exceeded",
                            None,
                        ),
                        _ => s.tr_args(
                            "uploadIssueTooLargeNamed",
                            &[("name", first.name.trim()), ("limit", &lim)],
                        ),
                    };
                    s.show_toast(msg, OpsToastTone::Warning);
                }
                execute_local_file_upload(s, scope, target.channel_id, valid_paths);
            } else if !quota_rejected.is_empty() {
                let has_storage = quota_rejected
                    .iter()
                    .any(|f| f.reason == QReason::WorkspaceStorageExceeded);
                let has_single = quota_rejected
                    .iter()
                    .any(|f| f.reason == QReason::SingleFileLimitExceeded);
                let primary = if has_storage && !has_single {
                    QReason::WorkspaceStorageExceeded
                } else {
                    QReason::SingleFileLimitExceeded
                };
                s.present_upload_quota_blocked(
                    QSource::ChatAttachment,
                    primary,
                    quota_rejected,
                    0,
                    max_bytes,
                    (storage_required > 0).then_some(storage_required),
                );
            }
        });
    };
    #[cfg(not(target_arch = "wasm32"))]
    fn execute_local_file_upload(
        s: ClientStore,
        scope: ComposerScope,
        channel_id: Uuid,
        paths: Vec<(String, String)>,
    ) => {
        use crate::live_api_ext::{AttachmentUploadTarget, PendingUploadCandidate as Cand};
        if !s.is_live_connected_untracked() {
            s.show_toast(s.tr("toastCannotUploadOffline"), OpsToastTone::Warning);
            return;
        }
        let in_edit_mode = match scope {
            ComposerScope::Main => s.editing_message_id.get_untracked().is_some(),
            ComposerScope::Thread => s.thread_editing_message_id.get_untracked().is_some(),
        };
        if in_edit_mode {
            return;
        }
        let Some(target) = AttachmentUploadTarget::capture_for_scope(s, scope) else { return };
        if target.channel_id != channel_id {
            return;
        }
        let max_bytes = s.effective_max_upload_bytes_untracked();
        crate::live_api::spawn_app(async move {
            let res = blocking(move || paths.into_iter().map(|(raw_path, mime)| {
                let p = std::path::PathBuf::from(&raw_path);
                if !is_safe_local_file_path(&p) {
                    return Err(());
                }
                let nm = p.file_name().and_then(|n| n.to_str()).unwrap_or("attachment.bin").to_string();
                let meta = std::fs::metadata(&p).map_err(|_| ())?;
                let ext = crate::attachments::file_extension_lower(&nm);
                if meta.is_dir() || APPLE_PACKAGE_EXTS.contains(&ext.as_str()) {
                    return Ok(Cand::DirectoryUnsupported { name: nm });
                }
                if !meta.is_file() { return Err(()); }
                let sz = meta.len();
                if sz == 0 {
                    return Ok(Cand::Empty { name: nm });
                }
                if sz > max_bytes {
                    return Ok(Cand::TooLarge {
                        name: nm,
                        size_bytes: Some(sz),
                        limit_bytes: max_bytes,
                    });
                }
                let b = std::fs::read(&p).map_err(|_| ())?;
                let norm = crate::media::normalize_upload_mime(&mime, &nm, &b);
                Ok(Cand::Valid { name: nm, mime: norm, bytes: b })
            }).collect::<Vec<_>>()).await.unwrap_or_default();
            let in_edit_now = match scope {
                ComposerScope::Main => s.editing_message_id.get_untracked().is_some(),
                ComposerScope::Thread => s.thread_editing_message_id.get_untracked().is_some(),
            };
            if in_edit_now || !target.matches_store(s) { return; }
            let mut cands = Vec::with_capacity(res.len());
            for r in res {
                match r {
                    Ok(c) => cands.push(c),
                    Err(()) => s.show_toast(s.tr("errFileReadFailed"), OpsToastTone::Error),
                }
            }
            let has_stageable = cands.iter().any(|c| match c {
                Cand::Valid { name, mime, .. } => {
                    crate::media_staging::is_stageable_media_item(name, mime)
                }
                _ => false,
            });
            let all_stageable_or_media_meta = has_stageable
                && cands.iter().all(|c| match c {
                    Cand::Valid { name, mime, .. } => {
                        crate::media_staging::is_stageable_media_item(name, mime)
                    }
                    Cand::TooLarge { name, .. } => {
                        crate::media_staging::is_stageable_media_item(name, "")
                    }
                    Cand::Empty { .. } => true,
                    Cand::DirectoryUnsupported { .. } | Cand::StorageQuotaExceeded { .. } => false,
                });
            if all_stageable_or_media_meta {
                let native_items: Vec<oarchat_nshm::NativePickedMedia> = cands
                    .into_iter()
                    .filter_map(|c| match c {
                        Cand::Valid { name, mime, bytes } => {
                            Some(oarchat_nshm::NativePickedMedia::Read { name, mime, bytes })
                        }
                        Cand::TooLarge {
                            name, size_bytes, ..
                        } => Some(oarchat_nshm::NativePickedMedia::TooLarge {
                            name,
                            size: size_bytes.unwrap_or(0),
                        }),
                        Cand::Empty { name } => Some(oarchat_nshm::NativePickedMedia::Read {
                            name,
                            mime: String::new(),
                            bytes: Vec::new(),
                        }),
                        Cand::DirectoryUnsupported { .. } | Cand::StorageQuotaExceeded { .. } => {
                            None
                        }
                    })
                    .collect();
                let append_sid =
                    crate::media_staging::matching_append_session_id(s, target);
                crate::media_staging::ingest_native_picked_into_staging(
                    s,
                    target,
                    max_bytes,
                    append_sid,
                    native_items,
                );
                return;
            }
            crate::live_api_ext::ingest_composer_upload_candidates(s, target, cands);
        });
    };
    pub fn handle_file_drop_for_scope(s: ClientStore, scope: ComposerScope, ev: &FileDropEvent) => {
        use crate::live_api_ext::AttachmentUploadTarget;
        let in_edit_mode = match scope {
            ComposerScope::Main => s.editing_message_id.get_untracked().is_some(),
            ComposerScope::Thread => s.thread_editing_message_id.get_untracked().is_some(),
        };
        if in_edit_mode {
            return;
        }
        if !s.is_live_connected_untracked() {
            s.show_toast(s.tr("toastCannotUploadOffline"), OpsToastTone::Warning);
            return;
        }
        let Some(target) = AttachmentUploadTarget::capture_for_scope(s, scope) else { return };
        let max_bytes = s.effective_max_upload_bytes_untracked();
        if !ev.files.is_empty() {
            let all_stageable_media = ev.files.iter().all(|f| {
                let norm = crate::media::normalize_upload_mime(&f.mime, &f.name, f.data.bytes());
                crate::media_staging::is_stageable_media_item(&f.name, &norm)
            });
            if all_stageable_media {
                let append_sid =
                    crate::media_staging::matching_append_session_id(s, target);
                crate::media_staging::ingest_picked_files_into_staging(
                    s,
                    target,
                    max_bytes,
                    append_sid,
                    ev.files.clone(),
                );
                return;
            }
            let files = ev.files.clone();
            crate::live_api::spawn_app(async move {
                let cands = picked_files_to_candidates_offloaded(files, max_bytes).await;
                let in_edit_now = match scope {
                    ComposerScope::Main => s.editing_message_id.get_untracked().is_some(),
                    ComposerScope::Thread => s.thread_editing_message_id.get_untracked().is_some(),
                };
                if in_edit_now || !target.matches_store(s) || cands.is_empty() {
                    return;
                }
                crate::live_api_ext::ingest_composer_upload_candidates(s, target, cands);
            });
            return;
        }
        #[cfg(not(target_arch = "wasm32"))]
        if !ev.uris.is_empty() {
            let pairs: Vec<(String, String)> = ev.uris.iter().enumerate().map(|(i, u)| {
                let m = ev.mime_types.get(i).cloned().unwrap_or_default();
                (u.clone(), m)
            }).collect();
            ingest_local_file_uris(s, scope, &pairs);
        }
    };
    fn handle_file_drop(s: ClientStore, ev: &FileDropEvent) => {
        handle_file_drop_for_scope(s, ComposerScope::Main, ev);
    };
    pub fn message_composer(store: ClientStore) -> View => {
        if store.composer_composing.get_untracked() { store.composer_composing.set(false); }
        let profile = store.viewport.get_untracked();
        let vf = store.viewport_flags_memo.get_untracked();
        let (compact, touch, box_ref, source_iref) = (vf.is_compact_shell, vf.is_touch_or_compact, element_ref(), element_ref());
        let (slash_open, slash_manual, slash_q, slash_dis) = (signal(false), signal(false), signal(String::new()), signal(None));
        let slash_sel = linked_signal(move || { let _ = slash_q.get(); 0usize });
        let (ment_open, ment_q, ment_dis) = (signal(false), signal(String::new()), signal(None));
        let ment_sel = linked_signal(move || { let _ = ment_q.get(); 0usize });

        let rh = ComposerRichHandle::new(&store.composer_draft.get_untracked(), compact, store.enter_to_send.get_untracked());
        let ph = rh.clone();
        bind_composer_rich_lifecycle(store, rh.clone(), slash_open, ment_open, move |ev| match ev {
            ComposerPluginEvent::SlashMove(d) => {
                let q = ph.active_slash_query_at_caret().map(|(_, _, q)| q).unwrap_or_default();
                let ch = collect_slash_nav_items(store, &q);
                if !ch.is_empty() { slash_sel.set(wrap_idx(slash_sel.get(), ch.len(), d)); }
            }
            ComposerPluginEvent::SlashClose => {
                if let Some((sp, _, _)) = ph.active_slash_query_at_caret() { slash_dis.set(Some(sp)); }
                slash_manual.set(false);
                slash_open.set(false);
                store.mark_escape_consumed();
            }
            ComposerPluginEvent::SlashConfirm => {
                let q = ph.active_slash_query_at_caret().map(|(_, _, q)| q).unwrap_or_default();
                let ch = collect_slash_nav_items(store, &q);
                if !ch.is_empty() {
                    let chosen = ch[slash_sel.get().min(ch.len() - 1)].clone();
                    slash_dis.set(None);
                    slash_sel.set(0);
                    slash_manual.set(false);
                    slash_open.set(false);
                    match chosen {
                        SlashNavItem::Builtin(sp) => ph.apply_block(sp.kind, store),
                        SlashNavItem::Custom(cc) => {
                            ph.replace_slash_query_with_text(&format!("/{} ", cc.command), store);
                        }
                    }
                }
            }
            ComposerPluginEvent::MentionMove(d) => {
                let q = store.mention_picker_query.get_untracked();
                let online_only = store.mention_picker_online_only.get_untracked();
                let ch = crate::mention_picker::collect_mention_results(store, &q, online_only).choices_only();
                if !ch.is_empty() { ment_sel.set(wrap_idx(ment_sel.get(), ch.len(), d)); }
            }
            ComposerPluginEvent::MentionDismiss => {
                if let Some((ap, _)) = ph.active_mention_at_caret() { ment_dis.set(Some(ap)); }
                batch(|| {
                    store.composer_mention_manual_open.set(false);
                    store.mention_picker_query.set(String::new());
                    store.mention_picker_online_only.set(false);
                });
                store.mark_escape_consumed();
            }
            ComposerPluginEvent::MentionConfirm => {
                let q = store.mention_picker_query.get_untracked();
                let online_only = store.mention_picker_online_only.get_untracked();
                let ch = crate::mention_picker::collect_mention_results(store, &q, online_only).choices_only();
                if !ch.is_empty() {
                    let idx = ment_sel.get().min(ch.len() - 1);
                    ment_sel.set(0);
                    ment_dis.set(None);
                    batch(|| {
                        store.composer_mention_manual_open.set(false);
                        store.mention_picker_query.set(String::new());
                        store.mention_picker_online_only.set(false);
                    });
                    apply_mention_choice(store, &ch[idx]);
                }
            }
            ComposerPluginEvent::TogglePreview => {
                commit_main_composer_ime(store, &ph, source_iref);
                store.composer_preview_mode.set(!store.composer_preview_mode.get_untracked());
            }
            ComposerPluginEvent::ToggleMode(m) => ph.apply_mode(m, store),
            ComposerPluginEvent::OpenInsertLink => open_insert_link_dialog(store),
            ComposerPluginEvent::EscapeDismiss => {
                store.mark_escape_consumed();
                if store.composer_emoji_open.get() { store.composer_emoji_open.set(false); }
                else if store.editing_message_id.get().is_some() {
                    cancel_editing_in_composer(store);
                } else if store.active_reply_target().is_some() { store.clear_reply_target(None); }
            }
            ComposerPluginEvent::SendMessage => {
                if !store.composer_composing.get_untracked() && !ph.session.composing() {
                    let _ = ph.sync_to_store(store);
                    let _ = store.try_send_composer(false);
                }
            }
            ComposerPluginEvent::EditLastMessage => {
                if !compact
                    && store.composer_draft.with_untracked(String::is_empty)
                    && store.editing_message_id.get_untracked().is_none()
                    && store.inline_editing_message_id.get_untracked().is_none()
                    && store.overlay.with_untracked(Option::is_none)
                {
                    let _ = store.start_edit_last_own_message();
                }
            }
            ComposerPluginEvent::LargePasteDetected(text) => {
                if store.editing_message_id.get_untracked().is_none() {
                    if text.chars().count() > store.effective_max_message_chars_untracked() {
                        let max_bytes = store.effective_max_upload_bytes_untracked();
                        if !convert_text_to_snippet_attachment_inner(
                            store,
                            text.clone(),
                            SnippetDraftAction::KeepUntouched,
                            true,
                            max_bytes,
                        ) && text.chars().count() <= 100_000
                        {
                            // Fallback if snippet upload cannot proceed (e.g. offline or attachment
                            // cap reached): restore into draft so user can split-send or trim.
                            let cur = store.composer_draft.get_untracked();
                            let merged = if cur.is_empty() {
                                text
                            } else {
                                format!("{cur}\n{text}")
                            };
                            let end_u16 = merged.encode_utf16().count();
                            apply_source_draft_update(store, merged, Some((end_u16, end_u16)));
                        }
                    } else if oarchat_markdown::should_suggest_code_attachment(&text) {
                        store.composer_large_paste.set(Some(text));
                    }
                }
            }
        });

        let composer_surface_active = computed(move || {
            let is_compact_now = store.viewport_flags_memo.get().is_compact_shell;
            store.overlay.get().is_none()
                && !store.settings_open.get()
                && !store.command_palette_open.get()
                && !store.pad_sidebar_drawer_open.get()
                && store.rail_view.get() == crate::state::RailView::Home
                && (!is_compact_now
                    || (store.mobile_chat_open.get()
                        && store.right_panel.get() == crate::state::RightPanel::None))
        });

        let sh = rh.clone();
        effect(move || {
            if !composer_surface_active.get() {
                if slash_open.get_untracked() {
                    slash_open.set(false);
                }
                return;
            }
            let has_slash_match = |q: &str| {
                if !filter_slash_modes(store, q).is_empty() {
                    return true;
                }
                let ql = q.trim().to_lowercase();
                store.custom_slash_commands.with(|list| {
                    list.iter().any(|c| {
                        c.enabled
                            && (ql.is_empty()
                                || c.command.to_lowercase().contains(&ql)
                                || c.description.to_lowercase().contains(&ql))
                    })
                })
            };
            let (open, q) = if slash_manual.get() {
                (true, String::new())
            } else if store.markdown_source_mode.get() {
                let sel = store.composer_selection.get();
                match store.composer_draft.with(|d| source_slash_query_at_caret(d, sel)) {
                    Some((sp, _, q)) if slash_dis.get() != Some(sp) && has_slash_match(&q) => (true, q),
                    _ => (false, String::new()),
                }
            } else {
                match sh.active_slash_query_at_caret() {
                    Some((sp, _, q)) if slash_dis.get() != Some(sp) && has_slash_match(&q) => (true, q),
                    _ => (false, String::new()),
                }
            };
            if slash_q.get_untracked() != q { slash_q.set(q); }
            slash_open.set(open);
        });
        let mh = rh.clone();
        let inline_ment_memo: Memo<Option<(usize, String)>> = computed(move || {
            if !composer_surface_active.get() {
                return None;
            }
            let (ap, q) = if store.markdown_source_mode.get() {
                let sel = store.composer_selection.get();
                let (ap, _, q) = store.composer_draft.with(|d| active_mention_query_at_caret(d, sel))?;
                (ap, q)
            } else {
                mh.active_mention_at_caret()?
            };
            if ment_dis.get() == Some(ap) { return None; }
            Some((ap, q))
        });
        const MAX_EMPTY_INLINE_MENTION_QUERY_CHARS: usize = 24;
        let last_inline_ment: Stored<Option<(usize, String)>> = stored(None);
        effect(move || {
            let inline = inline_ment_memo.get();
            if last_inline_ment.get() == inline {
                return;
            }
            last_inline_ment.replace(inline.clone());
            if let Some((_, ref iq)) = inline {
                if store.mention_picker_query.get_untracked() != *iq {
                    store.mention_picker_query.set(iq.clone());
                }
                if ment_q.get_untracked() != *iq {
                    ment_q.set(iq.clone());
                }
            } else if !(!compact && store.composer_mention_manual_open.get_untracked()) {
                if !store.mention_picker_query.with_untracked(String::is_empty) {
                    store.mention_picker_query.set(String::new());
                }
                if store.mention_picker_online_only.get_untracked() {
                    store.mention_picker_online_only.set(false);
                }
            }
        });
        effect(move || {
            let active_surf = composer_surface_active.get();
            let manual = !compact && store.composer_mention_manual_open.get();
            let inline = inline_ment_memo.get();
            if !active_surf {
                if ment_open.get_untracked() {
                    ment_open.set(false);
                }
                return;
            }
            let open = if manual {
                true
            } else if let Some((_, ref iq)) = inline {
                let has_matches =
                    !crate::mention_picker::collect_mention_results(store, iq, false).is_empty();
                has_matches || (!compact && iq.chars().count() <= MAX_EMPTY_INLINE_MENTION_QUERY_CHARS)
            } else {
                false
            };
            ment_open.set(open);
        });
        effect(move || {
            let pop = slash_open.get() || ment_open.get();
            if store.composer_popup_open.get_untracked() != pop {
                store.composer_popup_open.set(pop);
            }
        });
        cleanup(move || {
            let _ = store.composer_popup_open.try_set(false);
            let _ = store.composer_composing.try_set(false);
        });
        crate::message_stream::bind_debounced_draft_prewarm(store, store.composer_draft);

        let fh = rh.clone();
        let mask = computed(move || {
            if !store.formatting_bar_open.get() || store.composer_preview_mode.get() {
                return 0;
            }
            if store.markdown_source_mode.get() {
                let (sel_s, sel_e) = store.composer_selection.get();
                let active = store.composer_draft.with(|d| {
                    oarchat_markdown::detect_active_markdown_modes(d, sel_s, sel_e)
                });
                ALL_FORMATTING_MODES.into_iter().fold(0u16, |m, mode| {
                    m | if active.contains(mode) { ComposerRichHandle::mode_bit(mode) } else { 0 }
                })
            } else {
                fh.active_modes_mask()
            }
        });
        let banner = render_mode_banner(store, compact, touch);
        let over_limit_bar = render_over_limit_bar(store, compact, touch, false);
        let large_paste_banner = render_large_paste_banner(store, compact, touch);
        let auto_convert_undo_bar = render_auto_convert_undo_bar(store, compact, touch);
        let d_fmt = render_desktop_fmt_bar(store, rh.clone(), source_iref, mask, compact);
        let m_fmt = render_mobile_fmt_strip(store, rh.clone(), source_iref, mask, compact);
        let code_bar = composer_code_context_bar(store, rh.clone(), compact);
        let tbl_bar = composer_table_context_bar(store, rh.clone(), compact);
        let tray = render_attachment_tray(store, compact, touch);
        let slash_pop = render_slash_popup(store, rh.clone(), box_ref, profile, compact, touch, slash_open, slash_manual, slash_q, slash_sel, slash_dis);
        let ment_pop = render_mention_popup(store, box_ref, profile, compact, ment_open, inline_ment_memo, ment_sel, ment_dis);
        let plus_pop = render_desktop_plus_popover(store, box_ref, profile, compact, composer_surface_active);
        let sched_rh = rh.clone();
        let ime_sched_pending: Stored<bool> = stored(false);
        let schedule_pop = when(move || store.composer_schedule_menu_open.get() && composer_surface_active.get(), move || {
            let sched_rh_preset = sched_rh.clone();
            let sched_rh_custom = sched_rh.clone();
            let run_preset = std::rc::Rc::new(move |preset: u8| {
                store.composer_schedule_menu_open.set(false);
                let ch_id = store.active_channel_id.get_untracked();
                if ch_id.is_nil() {
                    return;
                }
                if store.is_live_restoring_untracked() {
                    store.toast_restoring_or_offline();
                    return;
                }
                let is_src = store.markdown_source_mode.get_untracked();
                let sh = sched_rh_preset.clone();
                let sess = (!is_src).then(|| sh.session.clone());
                crate::composer_editor::commit_ime_and_run_inner(
                    is_src,
                    source_iref,
                    sess,
                    store.composer_composing,
                    ime_sched_pending,
                    move || {
                        if !is_src {
                            let _ = sh.sync_to_store(store);
                        }
                    },
                    move || store.active_channel_id.get_untracked() == ch_id,
                    move || {
                        let draft = store.composer_draft.get_untracked().trim().to_string();
                        let (when, rec) = crate::integrations_api::preset_schedule_time(preset);
                        if draft.is_empty() {
                            store.schedule_draft_text.set(String::new());
                            store.schedule_draft_when.set(
                                when.with_timezone(&chrono::Local)
                                    .format("%Y-%m-%d %H:%M")
                                    .to_string(),
                            );
                            store.schedule_draft_recurrence.set(rec.to_string());
                            store.schedule_draft_ephemeral.set(false);
                            store.overlay.set(Some(ActiveOverlay::ScheduleComposer {
                                channel_id: ch_id,
                                parent_id: None,
                            }));
                            return;
                        }
                        crate::integrations_api::create_scheduled_message_with_origin(
                            store,
                            ch_id,
                            None,
                            draft,
                            when,
                            rec.to_string(),
                            false,
                            false,
                            crate::integrations_api::ScheduleCreateOrigin::MainComposerDraft,
                        );
                    },
                );
            });
            let open_custom = move || {
                store.composer_schedule_menu_open.set(false);
                let ch_id = store.active_channel_id.get_untracked();
                if ch_id.is_nil() {
                    return;
                }
                let is_src = store.markdown_source_mode.get_untracked();
                let sh = sched_rh_custom.clone();
                let sess = (!is_src).then(|| sh.session.clone());
                crate::composer_editor::commit_ime_and_run_inner(
                    is_src,
                    source_iref,
                    sess,
                    store.composer_composing,
                    ime_sched_pending,
                    move || {
                        if !is_src {
                            let _ = sh.sync_to_store(store);
                        }
                    },
                    move || store.active_channel_id.get_untracked() == ch_id,
                    move || {
                        let (when, _) = crate::integrations_api::preset_schedule_time(1);
                        store
                            .schedule_draft_text
                            .set(store.composer_draft.get_untracked().trim().to_string());
                        store.schedule_draft_when.set(
                            when.with_timezone(&chrono::Local)
                                .format("%Y-%m-%d %H:%M")
                                .to_string(),
                        );
                        store.schedule_draft_recurrence.set("none".to_string());
                        store.schedule_draft_ephemeral.set(false);
                        store.overlay.set(Some(ActiveOverlay::ScheduleComposer {
                            channel_id: ch_id,
                            parent_id: None,
                        }));
                    },
                );
            };
            let item_h = [36.0, 44.0][touch as usize];
            let mk_item = move |id: &'static str, key: &'static str, cb: Box<dyn Fn()>| {
                ui_pressable(id, cb)
                    .w_full()
                    .min_h(px(item_h))
                    .px(px(10.0))
                    .py(px(6.0))
                    .rounded(px(8.0))
                    .hover(|s| s.bg(P::subtle()))
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .child(tide_icon(I::Clock, 14.0, P::ink3()))
                    .child(ui_txt(store.t(key), 13.0, FontWeight::MEDIUM, P::ink()).truncate())
            };
            let card = ui_col(2.0)
                .test_id("composer-schedule-popover")
                .w(px(248.0))
                .p(px(6.0))
                .rounded(px(12.0))
                .bg(P::menu_surface())
                .border_1()
                .border_color(P::menu_border())
                .shadow_lg()
                .child(
                    view().px(px(10.0)).py(px(4.0))
                        .child(ui_txt(store.t("scheduleMenuTitle"), 11.0, FontWeight::SEMIBOLD, P::ink4())),
                )
                .child(mk_item("schedule-preset-tonight", "schedulePresetTonight", {
                    let rp = run_preset.clone();
                    Box::new(move || rp(0))
                }))
                .child(mk_item("schedule-preset-tomorrow", "schedulePresetTomorrow", {
                    let rp = run_preset.clone();
                    Box::new(move || rp(1))
                }))
                .child(mk_item("schedule-preset-weekdays", "schedulePresetWeekdays", {
                    let rp = run_preset.clone();
                    Box::new(move || rp(2))
                }))
                .child(view().w_full().h(px(1.0)).my(px(4.0)).bg(P::line()))
                .child(mk_item("schedule-preset-custom", "schedulePresetCustom", Box::new(open_custom)))
                .child(mk_item("schedule-open-manager", "scheduleBannerManage", Box::new(move || {
                    store.composer_schedule_menu_open.set(false);
                    crate::integrations_api::load_scheduled_messages(store);
                    store.overlay.set(Some(ActiveOverlay::ScheduledMessages));
                })));
            overlay()
                .anchor(&box_ref)
                .placement(Placement::Top)
                .align(Align::End)
                .offset(Points(8.0))
                .margin(Points(12.0))
                .on_press_outside(move |_: &Point<Points>| store.composer_schedule_menu_open.set(false))
                .on_cancel(move |_: &()| {
                    store.mark_escape_consumed();
                    store.composer_schedule_menu_open.set(false);
                })
                .child(enter_popover(card, profile.reduce_motion))
        });
        let emoji_pop = when(move || !compact && store.composer_emoji_open.get() && composer_surface_active.get(), move || {
            overlay().anchor(&box_ref).placement(Placement::Top).align(Align::Start).offset(Points(8.0)).margin(Points(12.0))
                .on_press_outside(move |_: &Point<Points>| store.composer_emoji_open.set(false))
                .on_cancel(move |_: &()| {
                    store.mark_escape_consumed();
                    store.composer_emoji_open.set(false);
                })
                .child(crate::emoji_picker::desktop_emoji_popover_surface(store, profile))
        });

        let bsz = profile.chat_body_size();
        let blh = (([23.0, 24.0][compact as usize]) * profile.text_scale.clamp(1.0, 1.3)).round();
        let ed_h = rh.clone();
        let desktop_expand_btn = when(
            move || !compact && !store.composer_preview_mode.get(),
            move || {
                ui_pressable("composer-expand-btn", move || {
                    store.composer_expanded.set(!store.composer_expanded.get_untracked());
                })
                .flex_shrink_0()
                .w(px(24.0))
                .h(px(24.0))
                .mt(px(8.0))
                .mr(px(8.0))
                .rounded(px(6.0))
                .bg(move || [P::transparent(), P::accent_soft()][store.composer_expanded.get() as usize])
                .hover(|st| st.bg(P::subtle()))
                .tooltip(oarchat_tooltip(move || {
                    SharedString::from(store.tr(if store.composer_expanded.get() {
                        "composerCollapseEditor"
                    } else {
                        "composerExpandEditor"
                    }))
                }))
                .items_center()
                .justify_center()
                .child(dynamic(move || {
                    let expanded = store.composer_expanded.get();
                    tide_icon(
                        if expanded { I::Minimize2 } else { I::Maximize2 },
                        13.0,
                        if expanded { P::accent() } else { P::ink3() },
                    )
                }))
            },
        );
        let draft_field = view()
            .flex_1()
            .min_w(px(0.0))
            .pl(px(14.0))
            .pr(px(if compact { 14.0 } else { 4.0 }))
            .pt(px([12.0, 10.0][compact as usize]))
            .pb(px(6.0))
            .child(when(move || store.composer_preview_mode.get(), move || render_preview_canvas(store, compact, bsz, blh)))
            .child(when(move || !store.composer_preview_mode.get() && store.markdown_source_mode.get(), move || {
                render_source_mode_editor(store, source_iref, compact, bsz, blh, slash_open, slash_sel, slash_dis, ment_open, ment_sel, ment_dis)
            }))
            .child(when(move || !store.composer_preview_mode.get() && !store.markdown_source_mode.get(), move || {
                composer_rich_editor_view(store, ed_h.clone(), compact, bsz, blh, slash_dis, slash_sel, ment_dis, ment_sel)
            }));
        let draft_in = ui_row(0.0)
            .w_full()
            .items_start()
            .child(draft_field)
            .child(desktop_expand_btn);

        let has_c_memo = computed(move || {
            let over_limit = store.composer_draft.with(|d| d.trim().chars().count())
                > store.effective_max_message_chars();
            if over_limit {
                return false;
            }
            let text_ready = store.composer_draft.with(|d| !d.trim().is_empty())
                || store.composer_composing.get();
            if store.editing_message_id.get().is_some() {
                text_ready
            } else {
                text_ready
                    || store.pending_attachments.with(|a| !a.is_empty())
                    || crate::media_staging::has_stashed_media_for_scope(store, ComposerScope::Main)
            }
        });
        let editing_memo = computed(move || store.editing_message_id.get().is_some());
        let is_editing = move || editing_memo.get();
        let uploading_memo = computed(move || !editing_memo.get() && store.has_active_uploads(ComposerScope::Main));
        let has_c = move || has_c_memo.get();
        let is_up = move || uploading_memo.get();
        let hint_h = rh.clone();
        let send_h = rh;
        let ime_send_pending: Stored<bool> = stored(false);
        let trigger_send_rc: std::rc::Rc<dyn Fn()> = std::rc::Rc::new(move || {
            if store.composer_preview_mode.get_untracked() {
                store.composer_composing.set(false);
                let _ = store.try_send_composer(true);
                return;
            }
            let is_src = store.markdown_source_mode.get_untracked();
            let ch_id = store.active_channel_id.get_untracked();
            let edit_id = store.editing_message_id.get_untracked();
            let sh = send_h.clone();
            let sess = (!is_src).then(|| sh.session.clone());
            crate::composer_editor::commit_ime_and_run_inner(
                is_src,
                source_iref,
                sess,
                store.composer_composing,
                ime_send_pending,
                move || {
                    if !is_src {
                        let _ = sh.sync_to_store(store);
                    }
                },
                move || {
                    store.active_channel_id.get_untracked() == ch_id
                        && store.editing_message_id.get_untracked() == edit_id
                        && store.markdown_source_mode.get_untracked() == is_src
                        && !store.composer_preview_mode.get_untracked()
                },
                move || {
                    let _ = store.try_send_composer(true);
                },
            );
        });
        let mobile_focus_sheet = render_mobile_focus_sheet(
            store,
            profile,
            composer_surface_active,
            trigger_send_rc.clone(),
        );
        let trigger_send = move || trigger_send_rc();
        let char_counter = render_quiet_char_counter(
            store,
            "composer-char-counter",
            store.composer_draft,
            compact,
        );
        let toolbar = if compact {
            let strip = ui_row(0.0)
                .child(when(move || !is_editing(), move || {
                    mobile_thumb_icon_btn("composer-attach-btn", I::Plus, 18.0, "addAttachment", store, move || {
                        store.overlay.set(Some(ActiveOverlay::MobileComposerPlusTray));
                    })
                }))
                .child(mobile_thumb_text_chip("composer-format-btn", "Aa", move || store.formatting_bar_open.get(),
                    move || SharedString::from(store.tr(if store.formatting_bar_open.get() { "hideFormatting" } else { "showFormatting" })),
                    move || store.formatting_bar_open.set(!store.formatting_bar_open.get())))
                .child(mobile_thumb_text_chip("composer-mention-btn", "@", move || {
                    ment_open.get() || store.overlay.get() == Some(ActiveOverlay::MentionPicker)
                },
                    move || SharedString::from(store.tr("mentionMember")),
                    move || {
                        ment_dis.set(None);
                        if store.overlay.get_untracked() == Some(ActiveOverlay::MentionPicker) {
                            store.dismiss_mention_picker();
                        } else {
                            let init_q = inline_ment_memo.get_untracked().map(|(_, q)| q).unwrap_or_default();
                            crate::mention_picker::open_mobile_mention_sheet(store, false, init_q);
                        }
                    }))
                .child(mobile_thumb_icon_btn("composer-emoji-btn", I::Smile, 18.0, "emoji", store, move || {
                    store.emoji_target_message_id.set(None);
                    store.reaction_picker_anchor.set(crate::state::ReactionPickerAnchor::None);
                    store.emoji_picker_for_thread.set(false);
                    store.emoji_search_query.set(String::new());
                    store.emoji_category.set(0);
                    store.overlay.set(Some(ActiveOverlay::EmojiPicker));
                }))
                .child(when(move || !is_editing(), move || {
                    mobile_thumb_icon_btn("composer-image-btn", I::Image, 17.0, "photosAndVideos", store, move || trigger_composer_pick_media_for_scope(store, ComposerScope::Main))
                }))
                .child(when(move || !is_editing(), move || {
                    mobile_thumb_icon_btn("composer-schedule-btn", I::Clock, 17.0, "scheduleSendTooltip", store, move || {
                        store.composer_schedule_menu_open.set(!store.composer_schedule_menu_open.get_untracked());
                    })
                }))
                .child(mobile_thumb_icon_btn("composer-expand-btn", I::Maximize2, 16.0, "composerExpandEditor", store, move || {
                    store.composer_expanded.set(true);
                }));
            let send_btn = crate::attachments::render_composer_send_button_ext("composer-send-btn", store, has_c, is_up, is_editing, true, trigger_send);
            ui_row(4.0).w_full().pl(px(7.0)).pr(px(4.0)).pb(px(4.0)).justify_between().items_center()
                .child(scroll().horizontal().bounces(false).oarchat_horizontal_scroll().flex_1().min_w(px(0.0)).fading_edge_length(|| nsh_core::FadingEdge::both(px(14.0))).child(strip))
                .child(ui_row(4.0).flex_shrink_0().items_center().child(char_counter).child(send_btn))
        } else {
            let mk_attach = move || if touch {
                let circle = view()
                    .w(px(32.0))
                    .h(px(32.0))
                    .rounded(px(R::FULL))
                    .bg(move || [P::subtle(), P::accent_soft()][store.composer_plus_menu_open.get() as usize])
                    .border_1()
                    .border_color(move || [P::line(), P::accent_border()][store.composer_plus_menu_open.get() as usize])
                    .items_center()
                    .justify_center()
                    .child(tide_icon(I::Plus, 17.0, move || [P::ink2(), P::accent()][store.composer_plus_menu_open.get() as usize]));
                ui_pressable("composer-attach-btn", move || {
                    store.composer_emoji_open.set(false);
                    store.composer_mention_manual_open.set(false);
                    slash_manual.set(false);
                    slash_open.set(false);
                    store.composer_plus_menu_open.set(!store.composer_plus_menu_open.get_untracked());
                })
                .w(px(44.0))
                .h(px(44.0))
                .rounded(px(10.0))
                .hover(|s| s.bg(P::subtle()))
                .tooltip(oarchat_tooltip(move || SharedString::from(store.tr("addAttachment"))))
                .items_center()
                .justify_center()
                .child(circle)
            } else {
                ui_pressable("composer-attach-btn", move || {
                    store.composer_emoji_open.set(false);
                    store.composer_mention_manual_open.set(false);
                    slash_manual.set(false);
                    slash_open.set(false);
                    store.composer_plus_menu_open.set(!store.composer_plus_menu_open.get_untracked());
                })
                .w(px(26.0))
                .h(px(26.0))
                .rounded(px(R::FULL))
                .bg(move || [P::subtle(), P::accent_soft()][store.composer_plus_menu_open.get() as usize])
                .border_1()
                .border_color(move || [P::line(), P::accent_border()][store.composer_plus_menu_open.get() as usize])
                .hover(|s| s.bg(move || [P::well(), P::accent_soft_hover()][store.composer_plus_menu_open.get() as usize]).border_color(P::line_strong()))
                .tooltip(oarchat_tooltip(move || SharedString::from(store.tr("addAttachment"))))
                .items_center()
                .justify_center()
                .child(tide_icon(I::Plus, 15.5, move || [P::ink2(), P::accent()][store.composer_plus_menu_open.get() as usize]))
            };
            let tool_sz = if touch { 44.0 } else { 26.0 };
            let tool_rad = if touch { 10.0 } else { 6.0 };
            let slash_btn = ui_pressable("composer-slash-btn", move || {
                store.composer_emoji_open.set(false);
                store.composer_plus_menu_open.set(false);
                store.composer_mention_manual_open.set(false);
                if slash_open.get_untracked() {
                    slash_manual.set(false);
                    slash_open.set(false);
                } else {
                    slash_dis.set(None);
                    slash_sel.set(0);
                    slash_manual.set(true);
                }
            })
            .w(px(tool_sz)).h(px(tool_sz)).rounded(px(tool_rad))
            .bg(move || [P::transparent(), P::subtle()][slash_open.get() as usize])
            .hover(move |s| s.bg(P::subtle()))
            .tooltip(oarchat_tooltip(move || SharedString::from(store.tr("slashCommandsTitle"))))
            .items_center().justify_center()
            .child(
                text("/")
                    .font_family(TideFontFamilies::MONO)
                    .text_size(px(if touch { 15.0 } else { 13.0 }))
                    .font_weight(FontWeight::BOLD)
                    .text_color(move || [P::ink3(), P::ink2()][slash_open.get() as usize]),
            );
            let aa = ui_pressable("composer-format-btn", move || store.formatting_bar_open.set(!store.formatting_bar_open.get()))
                .w(px(tool_sz)).h(px(tool_sz)).rounded(px(tool_rad))
                .bg(move || [P::transparent(), P::accent_soft()][store.formatting_bar_open.get() as usize])
                .hover(move |s| s.bg(move || [P::subtle(), P::accent_soft()][store.formatting_bar_open.get() as usize]))
                .tooltip(oarchat_tooltip(move || SharedString::from(store.tr(if store.formatting_bar_open.get() { "hideFormatting" } else { "showFormatting" }))))
                .items_center().justify_center()
                .child(text("Aa").text_size(px(if touch { 14.0 } else { 12.0 })).font_weight(FontWeight::SEMIBOLD)
                    .text_color(move || [P::ink3(), P::accent()][store.formatting_bar_open.get() as usize]));
            let left = ui_row(3.0)
                .child(when(move || !is_editing(), mk_attach))
                .child(slash_btn)
                .child(aa)
                .child(desktop_icon_btn("composer-mention-btn", I::At, "mentionMember", store, move || ment_open.get(), move || {
                    store.composer_emoji_open.set(false);
                    store.composer_plus_menu_open.set(false);
                    slash_manual.set(false);
                    slash_open.set(false);
                    if ment_open.get_untracked() {
                        if let Some((ap, _)) = inline_ment_memo.get_untracked() {
                            ment_dis.set(Some(ap));
                        }
                        batch(|| {
                            store.composer_mention_manual_open.set(false);
                            store.mention_picker_query.set(String::new());
                            store.mention_picker_online_only.set(false);
                        });
                    } else {
                        ment_dis.set(None);
                        ment_sel.set(0);
                        batch(|| {
                            store.mention_picker_query.set(String::new());
                            store.mention_picker_online_only.set(false);
                            store.composer_mention_manual_open.set(true);
                        });
                    }
                }))
                .child(desktop_icon_btn("composer-emoji-btn", I::Smile, "emoji", store, move || store.composer_emoji_open.get(), move || {
                    store.composer_plus_menu_open.set(false);
                    store.composer_mention_manual_open.set(false);
                    slash_manual.set(false);
                    slash_open.set(false);
                    let next = !store.composer_emoji_open.get();
                    if next {
                        store.emoji_target_message_id.set(None);
                        store.reaction_picker_anchor.set(crate::state::ReactionPickerAnchor::None);
                        store.emoji_picker_for_thread.set(false);
                        store.emoji_search_query.set(String::new());
                        store.emoji_category.set(0);
                        store.overlay.set(None);
                    }
                    store.composer_emoji_open.set(next);
                }));
            let is_mac = nsh_core::prelude::try_apple_keys().unwrap_or(cfg!(target_os = "macos"));
            let right_status = dynamic(move || {
                let _loc = store.locale.get();
                if is_up() {
                    return crate::attachments::render_composer_upload_status_badge(store, ComposerScope::Main)
                        .into_element();
                }
                let txt = if is_editing() {
                    if store.enter_to_send.get() {
                        store.tr("inlineEditHint")
                    } else {
                        let mod_lbl = if is_mac { "⌘" } else { "Ctrl" };
                        store.tr_args("inlineEditHintMod", &[("mod", mod_lbl)])
                    }
                } else if !store.markdown_source_mode.get() && hint_h.is_caret_in_code_block() {
                    let mod_lbl = if is_mac { "⌘" } else { "Ctrl" };
                    store.tr_args("composerCodeBlockSendHint", &[("mod", mod_lbl)])
                } else if store.enter_to_send.get() {
                    store.tr("nshComposerHint")
                } else {
                    store.tr("modEnterToSend")
                };
                text(txt).text_size(px(11.0)).text_color(P::ink3()).into_element()
            });
            let sched_btn = when(move || !is_editing(), move || {
                ui_pressable("composer-schedule-btn", move || {
                    store.composer_emoji_open.set(false);
                    store.composer_plus_menu_open.set(false);
                    store.composer_schedule_menu_open.set(!store.composer_schedule_menu_open.get_untracked());
                })
                .w(px(if touch { 44.0 } else { 28.0 }))
                .h(px(if touch { 44.0 } else { 28.0 }))
                .rounded(px(if touch { 10.0 } else { 7.0 }))
                .bg(move || [P::subtle(), P::accent_soft()][store.composer_schedule_menu_open.get() as usize])
                .border_1()
                .border_color(move || [P::line(), P::accent_border()][store.composer_schedule_menu_open.get() as usize])
                .hover(|s| s.border_color(P::line_strong()))
                .tooltip(oarchat_tooltip(move || SharedString::from(store.tr("scheduleSendTooltip"))))
                .items_center()
                .justify_center()
                .child(tide_icon(I::Clock, 14.0, move || [P::ink2(), P::accent()][store.composer_schedule_menu_open.get() as usize]))
            });
            let send = crate::attachments::render_composer_send_button_ext("composer-send-btn", store, has_c, is_up, is_editing, touch, trigger_send);
            ui_row(0.0).w_full().pl(px(if touch { 6.0 } else { 10.0 })).pr(px(8.0)).pt(px(2.0)).pb(px(if touch { 6.0 } else { 8.0 })).justify_between()
                .child(left).child(ui_row(8.0).items_center().child(char_counter).child(right_status).child(sched_btn).child(send))
        };

        let drop_zone = view().test_id("composer-drop-zone").element_ref(&box_ref).w_full().rounded(px(14.0))
            .border_1().border_color(P::line_strong()).transition().focus_within(|s| s.border_color(P::accent_border()))
            .overflow_hidden().flex_col();
        if compact {
            view().test_id("mobile-composer-container").flex_shrink_0().w_full().bg(P::surface()).border_t_1().border_color(P::line()).px(px(12.0)).pt(px(8.0))
                .pb(move || {
                    let kb = keyboard_height().0.max(0.0);
                    let sb = store.viewport_chrome_memo.get().safe_bottom.max(0.0);
                    px(if kb > 0.0 { kb + 8.0 } else { 10.0 + sb })
                }).flex_col()
                .child(slash_pop).child(ment_pop).child(schedule_pop).child(mobile_focus_sheet)
                .child(banner).child(over_limit_bar).child(large_paste_banner).child(auto_convert_undo_bar).child(tray)
                .child(drop_zone.on_file_drop(move |ev: &FileDropEvent| handle_file_drop(store, ev)).bg(P::subtle()).child(code_bar).child(tbl_bar).child(draft_in).child(m_fmt).child(toolbar))
        } else {
            view().w_full().px(px(20.0)).pt(px(6.0)).pb(px(14.0))
                .child(slash_pop).child(ment_pop).child(plus_pop).child(emoji_pop).child(schedule_pop)
                .child(drop_zone.bg(P::surface()).shadow_sm().child(banner).child(over_limit_bar).child(large_paste_banner).child(auto_convert_undo_bar).child(d_fmt).child(code_bar).child(tbl_bar).child(tray).child(draft_in).child(toolbar))
        }
    };
    fn render_desktop_plus_popover(
        store: ClientStore,
        box_ref: ElementRef,
        profile: ViewportProfile,
        compact: bool,
        surface_active: Memo<bool>,
    ) -> impl IntoElement => when(
        move || {
            !compact
                && store.composer_plus_menu_open.get()
                && surface_active.get()
                && store.editing_message_id.get().is_none()
        },
        move || {
            let is_mac = nsh_core::prelude::try_apple_keys().unwrap_or(cfg!(target_os = "macos"));
            let (kbd_paste, kbd_upload) = if is_mac { ("⌘V", "⌘U") } else { ("Ctrl+V", "Ctrl+U") };
            let limit_lbl = crate::billing_view::format_upload_limit_label(
                store.effective_max_upload_bytes() as i64,
            );
            let max_s = MAX_ATTACHMENTS_PER_MSG.to_string();
            let mk_row = |id: &str,
                          icon_el: View,
                          title_k: &'static str,
                          sub_k: &'static str,
                          kbd: Option<&'static str>,
                          on_act: Box<dyn Fn()>| {
                let labels = ui_col(1.5)
                    .flex_1()
                    .min_w(px(0.0))
                    .child(ui_txt(store.tr(title_k), 13.0, FontWeight::SEMIBOLD, P::ink()).truncate())
                    .child(ui_txt(store.tr(sub_k), 11.0, FontWeight::NORMAL, P::ink3()).truncate());
                let mut row = ui_pressable(id, on_act)
                    .w_full()
                    .px(px(9.0))
                    .py(px(8.0))
                    .rounded(px(9.0))
                    .bg(P::transparent())
                    .hover(|st| st.bg(P::subtle()))
                    .flex_row()
                    .items_center()
                    .gap(px(10.0))
                    .child(icon_el)
                    .child(labels);
                if let Some(k) = kbd {
                    row = row.child(
                        view()
                            .flex_shrink_0()
                            .px(px(6.0))
                            .py(px(2.0))
                            .rounded(px(5.0))
                            .bg(P::keycap_bg())
                            .border_1()
                            .border_color(P::line())
                            .child(
                                ui_txt(k, 11.0, FontWeight::SEMIBOLD, P::ink3())
                                    .font_family(TideFontFamilies::MONO)
                                    .line_height(px(13.0)),
                            ),
                    );
                }
                row
            };

            let ic_media = view()
                .flex_shrink_0()
                .w(px(32.0))
                .h(px(32.0))
                .rounded(px(8.0))
                .bg(P::accent_soft())
                .border_1()
                .border_color(P::accent_border())
                .items_center()
                .justify_center()
                .child(tide_icon(I::Image, 16.0, P::accent()));
            let ic_files = view()
                .flex_shrink_0()
                .w(px(32.0))
                .h(px(32.0))
                .rounded(px(8.0))
                .bg(P::green_soft())
                .border_1()
                .border_color(P::green_border())
                .items_center()
                .justify_center()
                .child(tide_icon(I::Paperclip, 16.0, P::green()));
            let ic_code = view()
                .flex_shrink_0()
                .w(px(32.0))
                .h(px(32.0))
                .rounded(px(8.0))
                .bg(P::code_surface())
                .border_1()
                .border_color(P::accent_border())
                .items_center()
                .justify_center()
                .child(
                    ui_txt("{ }", 11.0, FontWeight::BOLD, P::accent())
                        .font_family(TideFontFamilies::MONO),
                );

            let foot = view()
                .w_full()
                .mt(px(3.0))
                .pt(px(6.0))
                .px(px(9.0))
                .pb(px(3.0))
                .border_t_1()
                .border_color(P::line())
                .child(
                    ui_txt(
                        store.tr_args("composerAttachLimitFoot", &[("max", &max_s), ("limit", &limit_lbl)]),
                        11.0,
                        FontWeight::NORMAL,
                        P::ink3(),
                    )
                    .tabular_nums()
                    .truncate(),
                );

            let card = view()
                .test_id("composer-desktop-plus-menu")
                .w(px(286.0))
                .rounded(px(13.0))
                .bg(P::menu_surface())
                .border_1()
                .border_color(P::line_strong())
                .shadow_lg()
                .p(px(6.0))
                .flex_col()
                .gap(px(2.0))
                .child(mk_row(
                    "composer-plus-media",
                    ic_media,
                    "composerAttachMenuMediaTitle",
                    "composerAttachMenuMediaSub",
                    Some(kbd_paste),
                    Box::new(move || {
                        store.composer_plus_menu_open.set(false);
                        trigger_composer_pick_media_for_scope(store, ComposerScope::Main);
                    }),
                ))
                .child(mk_row(
                    "composer-plus-files",
                    ic_files,
                    "composerAttachMenuFilesTitle",
                    "composerAttachMenuFilesSub",
                    Some(kbd_upload),
                    Box::new(move || {
                        store.composer_plus_menu_open.set(false);
                        trigger_composer_pick_files_for_scope(store, ComposerScope::Main);
                    }),
                ))
                .child(mk_row(
                    "composer-plus-code",
                    ic_code,
                    "composerAttachMenuCodeTitle",
                    "composerAttachMenuCodeSub",
                    None,
                    Box::new(move || {
                        store.composer_plus_menu_open.set(false);
                        apply_composer_block(store, ComposerBlockKind::CodeFence);
                    }),
                ))
                .child(foot);

            overlay()
                .anchor(&box_ref)
                .placement(Placement::Top)
                .align(Align::Start)
                .offset(Points(8.0))
                .margin(Points(12.0))
                .on_press_outside(move |_: &Point<Points>| store.composer_plus_menu_open.set(false))
                .on_cancel(move |_: &()| {
                    store.mark_escape_consumed();
                    store.composer_plus_menu_open.set(false);
                })
                .child(enter_popover(card, profile.reduce_motion))
        },
    );
    pub fn channel_file_drop_overlay(store: ClientStore) -> View => {
        view()
            .absolute()
            .inset_0()
            .pointer_events(PointerEvents::None)
            .child(when(
                move || {
                    store.composer_drag_hover.get()
                        && store.overlay.with(Option::is_none)
                        && store.editing_message_id.get().is_none()
                },
                move || {
                    let rm = store.viewport.get_untracked().reduce_motion;
                    let target_name = store.active_channel_meta_memo.with_untracked(|ch| match ch {
                        Some(c) if c.kind == "dm" || c.kind == "direct" => format!("@{}", c.name),
                        Some(c) => format!("#{}", c.name),
                        None => store.tr("dropFilesTitle"),
                    });
                    let limit_lbl = crate::billing_view::format_upload_limit_label(
                        store.effective_max_upload_bytes() as i64,
                    );
                    let max_s = MAX_ATTACHMENTS_PER_MSG.to_string();
                    let mk_chip = |lbl: String| {
                        view()
                            .px(px(9.0))
                            .py(px(3.5))
                            .rounded(px(R::FULL))
                            .bg(P::surface())
                            .border_1()
                            .border_color(P::line_strong())
                            .child(ui_txt(lbl, 11.0, FontWeight::SEMIBOLD, P::ink2()).tabular_nums())
                    };
                    let icon_stack = view()
                        .w(px(60.0))
                        .h(px(60.0))
                        .rounded(px(16.0))
                        .bg(P::accent_soft())
                        .border_1()
                        .border_color(P::accent_border())
                        .items_center()
                        .justify_center()
                        .child(tide_icon(I::Upload, 26.0, P::accent()));
                    let chips = ui_row(6.0)
                        .flex_wrap()
                        .justify_center()
                        .child(mk_chip(store.tr("composerDropChipMedia")))
                        .child(mk_chip(store.tr("composerDropChipAv")))
                        .child(mk_chip(store.tr("composerDropChipDocs")))
                        .child(mk_chip(store.tr_args(
                            "composerDropChipLimit",
                            &[("limit", &limit_lbl), ("max", &max_s)],
                        )));
                    let inner = ui_col(12.0)
                        .test_id("channel-file-drop-overlay")
                        .size_full()
                        .rounded(px(12.0))
                        .bg(P::sheet_bg())
                        .opacity(0.95)
                        .border(px(1.5))
                        .border_dashed()
                        .border_color(P::accent())
                        .p(px(24.0))
                        .items_center()
                        .justify_center()
                        .child(icon_stack)
                        .child(ui_txt(
                            store.tr_args("composerDropToChannelTitle", &[("target", &target_name)]),
                            16.0,
                            FontWeight::BOLD,
                            P::ink(),
                        ))
                        .child(
                            ui_txt(store.tr("composerDropToChannelSub"), 13.0, FontWeight::NORMAL, P::ink2())
                                .text_center(),
                        )
                        .child(chips);
                    enter_surface_fade(view().size_full().p(px(10.0)).child(inner), rm)
                },
            ))
    };
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn is_safe_local_file_path(path: &std::path::Path) -> bool => {
        use std::path::Component;
        if !path.is_absolute() {
            return false;
        }
        for comp in path.components() {
            match comp {
                Component::ParentDir | Component::CurDir => return false,
                Component::Prefix(p) => {
                    use std::path::Prefix;
                    if matches!(p.kind(), Prefix::UNC(_, _) | Prefix::VerbatimUNC(_, _) | Prefix::DeviceNS(_)) {
                        return false;
                    }
                }
                Component::RootDir | Component::Normal(_) => {}
            }
        }
        true
    };
    #[cfg(not(target_arch = "wasm32"))]
    pub fn decode_file_uri_to_path(uri: &str) -> Option<std::path::PathBuf> => {
        let t = uri.trim();
        if t.is_empty() || t.chars().any(char::is_control) || t.contains(['?', '#']) {
            return None;
        }
        // Strictly require canonical `file://` scheme (reject bare paths and other schemes).
        // Char-boundary-safe prefix checks: `get(..n)` returns `None` instead of
        // panicking when byte `n` falls inside a multi-byte UTF-8 sequence.
        if !t.get(..7).is_some_and(|p| p.eq_ignore_ascii_case("file://")) {
            return None;
        }
        let after_scheme = &t[7..];
        // Allow ONLY empty authority (`file:///...`) or explicit `localhost` (`file://localhost/...`).
        let raw_path = if after_scheme.starts_with('/') {
            after_scheme
        } else if after_scheme
            .get(..9)
            .is_some_and(|h| h.eq_ignore_ascii_case("localhost"))
            && after_scheme.as_bytes().get(9) == Some(&b'/')
        {
            &after_scheme[9..]
        } else {
            return None;
        };
        if raw_path.starts_with("//") {
            return None;
        }
        let b = raw_path.as_bytes();
        let (mut out, mut i) = (Vec::with_capacity(b.len()), 0usize);
        while i < b.len() {
            if b[i] == b'%' {
                if i + 2 >= b.len() {
                    return None;
                }
                let hex = std::str::from_utf8(&b[i + 1..i + 3]).ok()?;
                let val = u8::from_str_radix(hex, 16).ok()?;
                out.push(val);
                i += 3;
            } else {
                out.push(b[i]);
                i += 1;
            }
        }
        let mut dec = String::from_utf8(out).ok()?;
        if dec.is_empty() || dec.chars().any(char::is_control) || dec.contains('\\') {
            return None;
        }
        if cfg!(windows) && dec.starts_with('/') && dec.len() >= 3 && dec.as_bytes()[1].is_ascii_alphabetic() && dec.as_bytes()[2] == b':' {
            dec.remove(0);
        }
        let path = std::path::PathBuf::from(dec);
        is_safe_local_file_path(&path).then_some(path)
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn u3_active_mention_query_handles_shift_enter_object_replacement_boundary_and_terminator() {
        assert_eq!(
            active_mention_query("hello\u{FFFC}@al"),
            Some(("hello\u{FFFC}".len(), "al".to_string())),
            "U+FFFC (WYSIWYG Shift+Enter hardBreak) must be a valid preceding boundary before @"
        );
        assert_eq!(
            active_mention_query("hello\u{FFFC}@"),
            Some(("hello\u{FFFC}".len(), String::new()))
        );
        assert_eq!(
            active_mention_query("@alice\u{FFFC}next"),
            None,
            "U+FFFC must terminate an active @mention query"
        );
        assert_eq!(
            active_mention_query("hello\u{FFFC}@alice\u{FFFC}@bo"),
            Some(("hello\u{FFFC}@alice\u{FFFC}".len(), "bo".to_string()))
        );
    }

    #[test]
    fn u8_reconcile_draft_mentions_preserves_markdown_metacharacter_nicknames_and_updates_length() {
        let uid1 = Uuid::new_v4();
        let uid2 = Uuid::new_v4();
        let uid3 = Uuid::new_v4();

        // 1. Wrapping an escaped underscore nickname `@Alice\_Dev` in **bold** must preserve DraftMention
        let old_esc = "hi @Alice\\_Dev";
        let new_bold = "hi **@Alice\\_Dev**";
        let mut mentions = vec![DraftMention {
            user_id: uid1,
            display_name: "Alice_Dev".to_string(),
            start: Utf16Offset(3),
            length: Utf16Offset("@Alice\\_Dev".encode_utf16().count() as u32),
        }];
        reconcile_draft_mentions_for_edit(old_esc, new_bold, &mut mentions);
        assert_eq!(mentions.len(), 1);
        assert_eq!(mentions[0].start.0, 5);
        assert_eq!(
            mentions[0].length.0 as usize,
            "@Alice\\_Dev".encode_utf16().count()
        );

        // 2. WYSIWYG serializing raw `@Alice_Dev` -> escaped `@Alice\_Dev` updates length cleanly
        let old_raw = "hi @Alice_Dev";
        let new_esc = "hi @Alice\\_Dev";
        let mut m_raw = vec![DraftMention {
            user_id: uid1,
            display_name: "Alice_Dev".to_string(),
            start: Utf16Offset(3),
            length: Utf16Offset("@Alice_Dev".encode_utf16().count() as u32),
        }];
        reconcile_draft_mentions_for_edit(old_raw, new_esc, &mut m_raw);
        assert_eq!(m_raw.len(), 1);
        assert_eq!(m_raw[0].start.0, 3);
        assert_eq!(
            m_raw[0].length.0 as usize,
            "@Alice\\_Dev".encode_utf16().count()
        );

        // 3. Nicknames with brackets (`Alice [Ops]`) and pipes (`Bob | PM`) survive wrapping edits
        let old_multi = "@Alice \\[Ops\\] and @Bob  PM";
        let new_multi = "**@Alice \\[Ops\\]** and *@Bob  PM*";
        let mut m_multi = vec![
            DraftMention {
                user_id: uid2,
                display_name: "Alice [Ops]".to_string(),
                start: Utf16Offset(0),
                length: Utf16Offset("@Alice \\[Ops\\]".encode_utf16().count() as u32),
            },
            DraftMention {
                user_id: uid3,
                display_name: "Bob | PM".to_string(),
                start: Utf16Offset("@Alice \\[Ops\\] and ".encode_utf16().count() as u32),
                length: Utf16Offset("@Bob  PM".encode_utf16().count() as u32),
            },
        ];
        reconcile_draft_mentions_for_edit(old_multi, new_multi, &mut m_multi);
        assert_eq!(m_multi.len(), 2);
        assert_eq!(m_multi[0].user_id, uid2);
        assert_eq!(m_multi[0].start.0, 2);
        assert_eq!(
            m_multi[0].length.0 as usize,
            "@Alice \\[Ops\\]".encode_utf16().count()
        );
        assert_eq!(m_multi[1].user_id, uid3);
        assert_eq!(
            m_multi[1].start.0 as usize,
            "**@Alice \\[Ops\\]** and *".encode_utf16().count()
        );
        assert_eq!(
            m_multi[1].length.0 as usize,
            "@Bob  PM".encode_utf16().count()
        );

        // 4. Appending alphanumeric continuation characters invalidates and drops the mention
        let mut m_drop = vec![DraftMention {
            user_id: uid1,
            display_name: "Alice_Dev".to_string(),
            start: Utf16Offset(3),
            length: Utf16Offset("@Alice\\_Dev".encode_utf16().count() as u32),
        }];
        reconcile_draft_mentions_for_edit("hi @Alice\\_Dev", "hi @Alice\\_DevX", &mut m_drop);
        assert!(m_drop.is_empty());
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn u5_convert_large_paste_validates_preconditions_before_mutating_draft() {
        use nsh_engine::EngineConfig;
        use nsh_testing::{Headless, windowed_root};

        #[component]
        fn U5LargePasteValidationFixture() -> impl IntoElement {
            let store = ClientStore::init_with_fixture(Some("chat_light"));
            let sample_paste = "fn main() {\n    println!(\"hello\");\n}\n".to_string();

            // 1. Edit mode: must NOT strip composer_draft or clear composer_large_paste
            store.editing_message_id.set(Some(Uuid::new_v4()));
            store.composer_draft.set(sample_paste.clone());
            store.composer_large_paste.set(Some(sample_paste.clone()));
            convert_large_paste_to_attachment(store, sample_paste.clone());
            assert_eq!(store.composer_draft.get_untracked(), sample_paste);
            assert_eq!(
                store.composer_large_paste.get_untracked(),
                Some(sample_paste.clone())
            );
            assert!(store.pending_attachments.with_untracked(Vec::is_empty));
            store.editing_message_id.set(None);

            // 2. Attachment cap reached: must show error toast and leave draft untouched
            store.pending_attachments.set(
                (0..MAX_ATTACHMENTS_PER_MSG)
                    .map(|i| AttachmentItem {
                        id: Uuid::new_v4(),
                        name: format!("file_{i}.txt"),
                        mime: "text/plain".to_string(),
                        size_bytes: 16,
                        width: None,
                        height: None,
                        thumbhash: None,
                    })
                    .collect(),
            );
            store.toast.set(None);
            store.composer_draft.set(sample_paste.clone());
            store.composer_large_paste.set(Some(sample_paste.clone()));
            convert_large_paste_to_attachment(store, sample_paste.clone());
            assert_eq!(store.composer_draft.get_untracked(), sample_paste);
            assert_eq!(
                store.composer_large_paste.get_untracked(),
                Some(sample_paste.clone())
            );
            assert_eq!(
                store.toast.get_untracked().map(|(_, tone)| tone),
                Some(OpsToastTone::Error)
            );
            store.pending_attachments.set(Vec::new());

            // 3. Live mode without valid AttachmentUploadTarget (offline / unverified / nil target):
            //    must show error toast and leave draft untouched
            store.live_mode.set(true);
            store.access_token.set(None);
            store.session_identity_verified.set(false);
            store.toast.set(None);
            store.composer_draft.set(sample_paste.clone());
            store.composer_large_paste.set(Some(sample_paste.clone()));
            convert_large_paste_to_attachment(store, sample_paste.clone());
            assert_eq!(store.composer_draft.get_untracked(), sample_paste);
            assert_eq!(
                store.composer_large_paste.get_untracked(),
                Some(sample_paste.clone())
            );
            assert!(store.pending_attachments.with_untracked(Vec::is_empty));
            assert_eq!(
                store.toast.get_untracked().map(|(_, tone)| tone),
                Some(OpsToastTone::Error)
            );

            // 4. Oversized paste (> max_upload_bytes): must open UploadQuotaBlocked dialog and leave draft untouched
            store.live_mode.set(false);
            store.toast.set(None);
            store.overlay.set(None);
            store.composer_draft.set(sample_paste.clone());
            store.composer_large_paste.set(Some(sample_paste.clone()));
            convert_large_paste_to_attachment_with_limit(store, sample_paste.clone(), 8);
            assert_eq!(store.composer_draft.get_untracked(), sample_paste);
            assert_eq!(
                store.composer_large_paste.get_untracked(),
                Some(sample_paste)
            );
            assert!(
                matches!(
                    store.overlay.get_untracked(),
                    Some(ActiveOverlay::UploadQuotaBlocked(ref info))
                        if info.primary_reason
                            == crate::state::UploadQuotaBlockReason::SingleFileLimitExceeded
                ),
                "oversized large paste must open UploadQuotaBlocked dialog"
            );

            view().child(text("u5-large-paste-ok"))
        }

        let mut cfg = EngineConfig::new(windowed_root::<U5LargePasteValidationFixture>());
        cfg.viewport = Size::new(Points(400.0), Points(200.0));
        let mut app = Headless::start(cfg).expect("start U5LargePasteValidationFixture");
        app.wait_for("text:u5-large-paste-ok")
            .expect("U5 large paste validation assertions must pass");
    }

    #[test]
    fn neutralize_mention_urls_blocks_underscore_www_in_markdown_and_wysiwyg() {
        use nsh_base::rich_editor::extensions::{ExtensionManager, kit};
        use nsh_base::rich_editor::formats::{DocFormat, MarkdownFormat};
        use nsh_base::rich_editor::model::Node;
        use oarchat_markdown::{InlineNode, MarkdownBlock};

        fn has_any_link_in_inlines(inlines: &[InlineNode]) -> bool {
            inlines.iter().any(|n| match n {
                InlineNode::Link { .. } => true,
                InlineNode::Strong(c)
                | InlineNode::Emphasis(c)
                | InlineNode::Strikethrough(c)
                | InlineNode::Spoiler(c) => has_any_link_in_inlines(c),
                _ => false,
            })
        }
        fn has_any_link(blocks: &[MarkdownBlock]) -> bool {
            blocks.iter().any(|b| match b {
                MarkdownBlock::Paragraph(ins) | MarkdownBlock::Heading { inlines: ins, .. } => {
                    has_any_link_in_inlines(ins)
                }
                MarkdownBlock::BlockQuote(bs)
                | MarkdownBlock::Callout { blocks: bs, .. }
                | MarkdownBlock::Details { blocks: bs, .. } => has_any_link(bs),
                MarkdownBlock::List { items, .. } => {
                    items.iter().any(|it| has_any_link(&it.blocks))
                }
                MarkdownBlock::Table(t) => {
                    t.headers.iter().any(|c| has_any_link_in_inlines(c))
                        || t.rows
                            .iter()
                            .any(|r| r.iter().any(|c| has_any_link_in_inlines(c)))
                }
                _ => false,
            })
        }

        let starter = kit::starter_kit().configure(serde_json::json!({
            "trailingNode": false,
            "typography": false
        }));
        let manager = ExtensionManager::with_core(vec![starter]).expect("valid schema");
        let schema = manager.schema().clone();

        for hostile in [
            "_www.evil.example/login_now",
            "a_www.evil.example/a_b",
            "*www.evil.example/login*",
            "www.evil.example/login",
        ] {
            // 1. Markdown source mode flow
            let md_source = format!(
                "hi @{} please check",
                escape_markdown_mention_label(hostile)
            );
            let parsed_md = oarchat_markdown::parse_message(&md_source);
            assert!(
                !has_any_link(&parsed_md.blocks),
                "Markdown mention for {hostile:?} produced clickable link: md={md_source:?}, blocks={:?}",
                parsed_md.blocks
            );

            // 2. WYSIWYG rich editor serialization flow
            let wysiwyg_label = sanitize_wysiwyg_mention_label(hostile);
            let doc = Node::from_json(
                &schema,
                &serde_json::json!({
                    "type": "doc",
                    "content": [{
                        "type": "paragraph",
                        "content": [{
                            "type": "text",
                            "text": format!("hi @{wysiwyg_label} please check")
                        }]
                    }]
                }),
            )
            .expect("build wysiwyg doc");
            let raw = MarkdownFormat::default()
                .serialize(&doc)
                .expect("serialize wysiwyg doc");
            let trimmed = raw.strip_suffix('\n').unwrap_or(&raw);
            let wysiwyg_md = oarchat_markdown::unescape_wysiwyg_extensions(trimmed);
            let parsed_wysiwyg = oarchat_markdown::parse_message(&wysiwyg_md);
            assert!(
                !has_any_link(&parsed_wysiwyg.blocks),
                "WYSIWYG mention for {hostile:?} produced clickable link: md={wysiwyg_md:?}, blocks={:?}",
                parsed_wysiwyg.blocks
            );
        }
    }

    #[test]
    fn long_message_helpers_split_utf8_detect_snippets_and_extract_preview_lines() {
        use crate::message_stream::{collapsed_long_message_excerpt, should_fold_long_message};
        use crate::state::{
            extract_snippet_preview_lines, format_grouped_usize, split_long_message_chunks,
            suggest_long_message_snippet_file,
        };

        assert_eq!(format_grouped_usize(950), "950");
        assert_eq!(format_grouped_usize(34_850), "34,850");
        assert_eq!(format_grouped_usize(1_234_567), "1,234,567");

        // Paragraph-preferred splitting + CJK UTF-8 safe hard boundary splitting
        let para_a = "Alpha paragraph ".repeat(8);
        let para_b = "Beta paragraph ".repeat(8);
        let combined = format!("{para_a}\n\n{para_b}");
        let chunks = split_long_message_chunks(&combined, 160);
        assert_eq!(chunks.len(), 2);
        assert!(chunks.iter().all(|c| c.chars().count() <= 160));
        assert!(chunks[0].starts_with("Alpha"));
        assert!(chunks[1].starts_with("Beta"));

        let cjk = "\u{4E2D}\u{6587}".repeat(120); // 240 chars, 720 UTF-8 bytes
        let cjk_chunks = split_long_message_chunks(&cjk, 100);
        assert_eq!(cjk_chunks.len(), 3);
        assert_eq!(cjk_chunks[0].chars().count(), 100);
        assert_eq!(cjk_chunks[1].chars().count(), 100);
        assert_eq!(cjk_chunks[2].chars().count(), 40);
        assert_eq!(cjk_chunks.concat(), cjk);

        // Fenced code blocks split across chunks must close & reopen ```lang cleanly.
        let code_lines: String = (0..12)
            .map(|i| format!("let value_{i} = compute_step({i});\n"))
            .collect();
        let fenced = format!("```rust\n{code_lines}```");
        let fenced_chunks = split_long_message_chunks(&fenced, 140);
        assert!(fenced_chunks.len() >= 2);
        for (idx, chunk) in fenced_chunks.iter().enumerate() {
            assert!(
                chunk.chars().count() <= 140,
                "fenced chunk {idx} exceeded limit: {}",
                chunk.chars().count()
            );
            assert!(
                chunk.starts_with("```rust\n"),
                "fenced chunk {idx} must reopen ```rust header, got: {chunk:?}"
            );
            assert!(
                chunk.ends_with("\n```"),
                "fenced chunk {idx} must close code fence, got: {chunk:?}"
            );
        }

        // Smart snippet file detection
        let (jn, jm) = suggest_long_message_snippet_file(r#"{"status":"ok","items":[1,2,3]}"#);
        assert_eq!(jn, "payload.json");
        assert_eq!(jm, "application/json");

        let (dn, dm) = suggest_long_message_snippet_file(
            "diff --git a/src/app.rs b/src/app.rs\n--- a/src/app.rs\n+++ b/src/app.rs\n@@ -1,2 +1,3 @@\n+let x = 1;",
        );
        assert_eq!(dn, "changes.diff");
        assert_eq!(dm, "text/x-diff");

        let (ln, _) = suggest_long_message_snippet_file(
            "2026-12-31T10:00:01Z [ERROR] worker crashed\n2026-12-31T10:00:02Z [WARN] retrying job\nstack backtrace:",
        );
        assert_eq!(ln, "output.log");

        let (mn, mm) = suggest_long_message_snippet_file(
            "# Architecture Review\n\n## Goals\n- [ ] Raise limit to 40k\n- [x] Add fold",
        );
        assert_eq!(mn, "notes.md");
        assert_eq!(mm, "text/markdown");

        let (tn, tm) = suggest_long_message_snippet_file("Just a long plain message with prose.");
        assert_eq!(tn, "message-snippet.txt");
        assert_eq!(tm, "text/plain");

        // 5-line inline preview extraction
        let ten_lines = (1..=10)
            .map(|i| format!("line-{i}: {}", "x".repeat(200)))
            .collect::<Vec<_>>()
            .join("\n");
        let (preview, total_lines) = extract_snippet_preview_lines(&ten_lines, 5);
        assert_eq!(total_lines, 10);
        assert_eq!(preview.lines().count(), 5);
        assert!(preview.lines().all(|l| l.chars().count() <= 160));

        // Seamless fold thresholds, no double-folding of short code blocks, & auto-closing fences
        assert!(!should_fold_long_message(&"a".repeat(1_800), false));
        assert!(should_fold_long_message(&"a".repeat(2_050), false));
        assert!(should_fold_long_message(&"a".repeat(1_600), true));
        let short_fenced = format!("```rust\n{}\n```", "let v = 1;\n".repeat(22));
        assert!(
            !should_fold_long_message(&short_fenced, false),
            "short code block already has native code collapse and must not double-fold"
        );
        let fenced_long = format!(
            "```rust\n{}",
            "let detailed_long_statement_value = compute_metric(123456);\n".repeat(45)
        );
        assert!(should_fold_long_message(&fenced_long, false));
        let excerpt = collapsed_long_message_excerpt(&fenced_long, false);
        assert!(
            excerpt.ends_with("```"),
            "collapsed excerpt must close unclosed code fence: {excerpt:?}"
        );

        // Source-mode huge paste excision leaves pre-existing draft text untouched
        let pasted_huge = "LINE\n".repeat(120);
        let combined_input = format!("See attached: {pasted_huge} thanks");
        let pending_excise = PendingSourcePaste {
            start_u16: "See attached: ".encode_utf16().count(),
            raw_pasted: pasted_huge,
            replacement: String::new(),
        };
        let (after_excise, caret) = apply_pending_source_paste(&combined_input, pending_excise);
        assert_eq!(after_excise, "See attached:  thanks");
        assert_eq!(caret, Some((14, 14)));
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn long_message_desktop_composer_stream_fold_and_snippet_card_flow() {
        use nsh_engine::EngineConfig;
        use nsh_testing::{Headless, windowed_root};
        use oarchat_protocol::models::{ClientConfigResponse, ClientMessagingLimitsDto};

        #[component]
        fn DesktopLongMsgFixture() -> impl IntoElement {
            let store = ClientStore::init_with_fixture(Some("chat_light"));
            store.apply_locale_local(oarchat_i18n::Locale::En);
            store.apply_client_config(&ClientConfigResponse {
                messaging_limits: ClientMessagingLimitsDto {
                    max_message_chars: 500,
                    max_draft_chars: 500,
                    max_attachments_per_msg: 10,
                },
                ..Default::default()
            });
            let long_msg_id = Uuid::from_u128(0x0000_0000_0000_4000_8000_0000_0000_9101);
            let ch_id = store.active_channel_id.get_untracked();
            let now = chrono::Utc::now();
            let long_body = (1..=32)
                .map(|i| format!("Section {i}: detailed architecture release note payload line."))
                .collect::<Vec<_>>()
                .join("\n");
            store.messages.update(|all| {
                all.push(crate::state::ChatMessageItem::new_base(
                    long_msg_id,
                    ch_id,
                    store.current_user_id.get_untracked(),
                    store.current_user_name.get_untracked(),
                    long_body,
                    now,
                    store.format_date_group(now),
                ));
            });

            let probe_status = signal(String::new());
            let set_under_80 = ui_pressable("lm-set-under-80", move || {
                store.composer_draft.set("a".repeat(300));
            })
            .w(px(8.0))
            .h(px(8.0));
            let set_warn_85 = ui_pressable("lm-set-warn-85", move || {
                store.composer_draft.set("a".repeat(425));
            })
            .w(px(8.0))
            .h(px(8.0));
            let set_over_json = ui_pressable("lm-set-over-json", move || {
                store.markdown_source_mode.set(true);
                let items = (0..35)
                    .map(|i| format!(r#"{{"id":{i},"note":"item-payload-{i}"}}"#))
                    .collect::<Vec<_>>()
                    .join(",\n  ");
                store
                    .composer_draft
                    .set(format!("{{\n  \"items\": [\n  {items}\n  ]\n}}"));
            })
            .w(px(8.0))
            .h(px(8.0));
            let set_over_split = ui_pressable("lm-set-over-split", move || {
                let p1 = "Paragraph one text ".repeat(20);
                let p2 = "Paragraph two text ".repeat(20);
                store.composer_draft.set(format!("{p1}\n\n{p2}"));
            })
            .w(px(8.0))
            .h(px(8.0));
            let try_send_over = ui_pressable("lm-try-send-over", move || {
                let ok = store.try_send_composer(true);
                probe_status.set(format!("over_send={ok}"));
            })
            .w(px(8.0))
            .h(px(8.0));
            let send_staged_snippet = ui_pressable("lm-send-snippet", move || {
                let ok = store.try_send_composer(true);
                let att_id = store.messages.with_untracked(|all| {
                    all.iter()
                        .rev()
                        .find_map(|m| m.attachments.first().map(|a| a.id))
                });
                probe_status.set(format!(
                    "snippet_send={ok};att={}",
                    att_id.map_or_else(String::new, |u| u.to_string())
                ));
            })
            .w(px(8.0))
            .h(px(8.0));
            let snapshot_state = ui_pressable("lm-snapshot", move || {
                let ch = store.active_channel_id.get_untracked();
                let msgs = store.messages.with_untracked(|all| {
                    all.iter()
                        .filter(|m| m.channel_id == ch)
                        .map(|m| m.body.chars().count())
                        .collect::<Vec<_>>()
                });
                let expanded = store.composer_expanded.get_untracked();
                let long_exp = store
                    .expanded_long_messages
                    .with_untracked(|s| s.contains(&long_msg_id));
                let fp_structured = store.file_preview_parsed.with_untracked(|p| {
                    matches!(
                        p.as_ref().map(|(_, v)| v.as_ref()),
                        Some(crate::file_preview::ParsedFilePreview::Structured(_))
                    )
                });
                let draft_len = store.composer_draft.with_untracked(|d| d.chars().count());
                let pending_n = store.pending_attachments.with_untracked(Vec::len);
                probe_status.set(format!(
                    "snap:msgs={};max_m={};exp={};long_exp={};fp_json={};draft={};att={}",
                    msgs.len(),
                    msgs.into_iter().max().unwrap_or(0),
                    expanded,
                    long_exp,
                    fp_structured,
                    draft_len,
                    pending_n
                ));
            })
            .w(px(8.0))
            .h(px(8.0));

            let probes = ui_row(2.0)
                .child(set_under_80)
                .child(set_warn_85)
                .child(set_over_json)
                .child(set_over_split)
                .child(try_send_over)
                .child(send_staged_snippet)
                .child(snapshot_state)
                .child(text(move || probe_status.get()).text_size(px(10.0)));

            view()
                .size_full()
                .flex_col()
                .bg(P::surface())
                .child(probes)
                .child(
                    view()
                        .flex_1()
                        .min_h(px(0.0))
                        .w_full()
                        .child(crate::message_stream::message_stream(store)),
                )
                .child(message_composer(store))
                .child(crate::panels::active_overlay_layer(store))
        }

        let mut cfg = EngineConfig::new(windowed_root::<DesktopLongMsgFixture>());
        cfg.viewport = Size::new(Points(1280.0), Points(800.0));
        let mut app = Headless::start(cfg).expect("start DesktopLongMsgFixture");
        let long_msg_id = Uuid::from_u128(0x0000_0000_0000_4000_8000_0000_0000_9101);

        // 1. Under 80%: quiet counter stays hidden
        app.wait_for("id:lm-set-under-80")
            .expect("desktop fixture must mount");
        app.press("id:lm-set-under-80").expect("set under 80%");
        app.settle();
        assert!(
            app.screen()
                .layout("id:composer-char-counter")
                .unwrap()
                .is_none(),
            "char counter must stay hidden below 80% threshold"
        );

        // 2. 80%..=100%: quiet tabular counter mounts, overflow bar hidden
        app.press("id:lm-set-warn-85").expect("set 85%");
        app.wait_for("id:composer-char-counter")
            .expect("char counter must mount at >=80%");
        assert!(
            app.screen()
                .layout("id:composer-over-limit-bar")
                .unwrap()
                .is_none(),
            "overflow bar must not appear at <=100%"
        );

        // 3. > 100% JSON draft: calm stone overflow bar mounts, direct send blocked
        app.press("id:lm-set-over-json")
            .expect("set over limit JSON");
        app.wait_for("id:composer-over-limit-bar")
            .expect("calm overflow bar must mount when draft > limit");
        app.press("id:lm-try-send-over")
            .expect("attempt direct send over limit");
        app.wait_for("text:over_send=false")
            .expect("try_send_composer must reject draft > limit");

        // 4. Convert to snippet + Undo back to text + Re-convert & send -> 5-line inline snippet card -> FilePreview modal
        app.press("id:composer-convert-overflow-btn")
            .expect("convert overflow JSON to snippet");
        app.wait_for("id:composer-auto-convert-undo-bar")
            .expect("auto-convert undo bar must appear");
        app.press("id:composer-undo-snippet-btn")
            .expect("undo snippet back to text");
        app.wait_for("id:composer-over-limit-bar")
            .expect("undo must restore over-limit draft");

        app.press("id:composer-convert-overflow-btn")
            .expect("re-convert overflow JSON to snippet");
        app.wait_for("id:composer-auto-convert-undo-bar")
            .expect("snippet staged again");
        app.press("id:lm-send-snippet")
            .expect("send staged snippet");
        app.settle();
        let snippet_line = app
            .screen()
            .texts()
            .into_iter()
            .find(|t| t.starts_with("snippet_send=true;att="))
            .expect("snippet message must send");
        let fid = snippet_line
            .trim_start_matches("snippet_send=true;att=")
            .to_string();
        assert!(!fid.is_empty());
        app.wait_for(&format!("id:att-snippet-card-{fid}"))
            .expect("5-line inline snippet card must render in stream");
        app.press(&format!("id:att-snippet-preview-{fid}"))
            .expect("open local multi-format FilePreview from snippet card");
        app.wait_for("id:file-preview-structured")
            .expect("clicking JSON snippet card must open FilePreview Structured Tree view");
        app.press("id:file-preview-close")
            .expect("close file preview modal");
        app.settle();

        // 5. Split-send > 100% prose draft into 2 messages
        app.press("id:lm-set-over-split")
            .expect("set over limit prose");
        app.wait_for("id:composer-split-send-btn")
            .expect("split send button must mount");
        app.press("id:composer-split-send-btn")
            .expect("split send draft into sequential messages");
        app.settle();
        app.press("id:lm-snapshot").expect("snapshot after split");
        app.settle();
        assert!(
            app.screen().texts().iter().any(|t| t.contains("draft=0")),
            "split send must clear composer draft"
        );

        // 6. Desktop Expandable Editor toggle
        app.press("id:composer-expand-btn")
            .expect("expand desktop editor");
        app.press("id:lm-snapshot").expect("snapshot expanded");
        app.settle();
        assert!(
            app.screen().texts().iter().any(|t| t.contains("exp=true")),
            "desktop expand button must set composer_expanded=true"
        );
        app.press("id:composer-expand-btn")
            .expect("collapse desktop editor");

        // 7. Seamless borderless fold/expand in stream
        app.wait_for(&format!("id:msg-long-fold-{long_msg_id}"))
            .expect("long message must render seamless fold wrapper");
        app.press(&format!("id:msg-long-toggle-{long_msg_id}"))
            .expect("expand long message");
        app.press("id:lm-snapshot").expect("snapshot long expanded");
        app.settle();
        assert!(
            app.screen()
                .texts()
                .iter()
                .any(|t| t.contains("long_exp=true")),
            "toggling long message must mark it expanded"
        );
        app.press(&format!("id:msg-long-toggle-{long_msg_id}"))
            .expect("collapse long message");
        app.press("id:lm-snapshot")
            .expect("snapshot long collapsed");
        app.settle();
        assert!(
            app.screen()
                .texts()
                .iter()
                .any(|t| t.contains("long_exp=false")),
            "toggling long message again must collapse it cleanly"
        );
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn long_message_mobile_focus_sheet_and_stream_fold_within_390px() {
        use nsh_engine::EngineConfig;
        use nsh_testing::{Headless, windowed_root};
        use oarchat_protocol::models::{ClientConfigResponse, ClientMessagingLimitsDto};

        #[component]
        fn MobileLongMsgFixture() -> impl IntoElement {
            let store = ClientStore::init_with_fixture(Some("chat_light"));
            store.apply_locale_local(oarchat_i18n::Locale::En);
            store.viewport.set(ViewportProfile {
                width: 390.0,
                is_touch: true,
                text_scale: 1.0,
                reduce_motion: true,
                chrome: Default::default(),
            });
            store.mobile_chat_open.set(true);
            store.apply_client_config(&ClientConfigResponse {
                messaging_limits: ClientMessagingLimitsDto {
                    max_message_chars: 400,
                    max_draft_chars: 400,
                    max_attachments_per_msg: 10,
                },
                ..Default::default()
            });
            let long_msg_id = Uuid::from_u128(0x0000_0000_0000_4000_8000_0000_0000_9202);
            let ch_id = store.active_channel_id.get_untracked();
            let now = chrono::Utc::now();
            store.messages.update(|all| {
                all.push(crate::state::ChatMessageItem::new_base(
                    long_msg_id,
                    ch_id,
                    store.current_user_id.get_untracked(),
                    store.current_user_name.get_untracked(),
                    "Mobile long update line.\n".repeat(24),
                    now,
                    store.format_date_group(now),
                ));
            });
            let set_over = ui_pressable("mob-lm-set-over", move || {
                store.composer_draft.set("Mobile draft text ".repeat(30));
            })
            .w(px(8.0))
            .h(px(8.0));

            view()
                .size_full()
                .flex_col()
                .bg(P::surface())
                .child(set_over)
                .child(
                    view()
                        .flex_1()
                        .min_h(px(0.0))
                        .w_full()
                        .child(crate::message_stream::message_stream(store)),
                )
                .child(message_composer(store))
        }

        let mut cfg = EngineConfig::new(windowed_root::<MobileLongMsgFixture>());
        cfg.viewport = Size::new(Points(390.0), Points(780.0));
        let mut app = Headless::start(cfg).expect("start MobileLongMsgFixture");
        let long_msg_id = Uuid::from_u128(0x0000_0000_0000_4000_8000_0000_0000_9202);

        // 1. Mobile stream fold mounts within 390px
        app.wait_for(&format!("id:msg-long-fold-{long_msg_id}"))
            .expect("mobile long message fold must render");
        let fold = app
            .screen()
            .layout(&format!("id:msg-long-fold-{long_msg_id}"))
            .unwrap()
            .expect("mobile fold layout");
        assert!(
            fold.bounds.origin.x.0 + fold.bounds.size.width.0 <= 390.5,
            "mobile long message fold must fit within 390px: {:?}",
            fold.bounds
        );

        // 2. Over-limit draft + Mobile full-height Focus Sheet via expand button
        app.press("id:mob-lm-set-over")
            .expect("set mobile over-limit draft");
        app.wait_for("id:composer-over-limit-bar")
            .expect("mobile overflow bar must render");
        let over_bar = app
            .screen()
            .layout("id:composer-over-limit-bar")
            .unwrap()
            .expect("mobile over bar layout");
        assert!(
            over_bar.bounds.origin.x.0 + over_bar.bounds.size.width.0 <= 390.5,
            "mobile overflow bar must fit within 390px: {:?}",
            over_bar.bounds
        );

        app.press("id:composer-expand-btn")
            .expect("open mobile full-height focus sheet");
        app.wait_for("id:composer-mobile-focus-sheet")
            .expect("mobile focus sheet must mount");
        // Only the focus sheet's overflow bar should be mounted (no duplicate test_id underneath)
        app.wait_for("id:composer-over-limit-bar")
            .expect("focus sheet must render single over-limit bar");
        let sheet = app
            .screen()
            .layout("id:composer-mobile-focus-sheet")
            .unwrap()
            .expect("mobile focus sheet layout");
        assert!(
            sheet.bounds.size.width.0 <= 390.5 && sheet.bounds.size.height.0 >= 700.0,
            "mobile focus sheet must fill mobile viewport cleanly: {:?}",
            sheet.bounds
        );
        app.wait_for("id:composer-mobile-focus-input")
            .expect("mobile focus sheet input must mount");
        app.press("id:composer-mobile-focus-close")
            .expect("close mobile focus sheet");
        app.settle();
        assert!(
            app.screen()
                .layout("id:composer-mobile-focus-sheet")
                .unwrap()
                .is_none(),
            "closing mobile focus sheet must unmount it"
        );
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn pasted_local_image_uri_goes_directly_to_media_staging_without_confirm_dialog() {
        use nsh_engine::EngineConfig;
        use nsh_testing::{Headless, windowed_root};

        let tmp_path =
            std::env::temp_dir().join(format!("oarchat-direct-paste-{}.png", Uuid::new_v4()));
        // Minimal valid 1x1 PNG bytes
        let png_bytes: &[u8] = &[
            0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, b'I', b'H',
            b'D', b'R', 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x02, 0x00, 0x00,
            0x00, 0x90, 0x77, 0x53, 0xDE, 0x00, 0x00, 0x00, 0x0C, b'I', b'D', b'A', b'T', 0x08,
            0xD7, 0x63, 0xF8, 0xCF, 0xC0, 0x00, 0x00, 0x03, 0x01, 0x01, 0x00, 0x18, 0xDD, 0x8D,
            0xB0, 0x00, 0x00, 0x00, 0x00, b'I', b'E', b'N', b'D', 0xAE, 0x42, 0x60, 0x82,
        ];
        std::fs::write(&tmp_path, png_bytes).expect("write temp png");
        let file_uri = format!("file://{}", tmp_path.to_str().unwrap());

        static TEST_URI: std::sync::Mutex<String> = std::sync::Mutex::new(String::new());
        *TEST_URI.lock().unwrap() = file_uri;

        #[component]
        fn DirectUriPasteFixture() -> impl IntoElement {
            let store = ClientStore::init_with_fixture(Some("chat_light"));
            store.live_mode.set(true);
            store.current_user_id.set(Some(Uuid::new_v4()));
            store.access_token.set(Some("test-tok".into()));
            store.session_identity_verified.set(true);
            let uri_c = TEST_URI.lock().unwrap().clone();
            let trigger = ui_pressable("direct-uri-paste-trigger", move || {
                handle_pasted_attachments_with_too_large(
                    store,
                    ComposerScope::Main,
                    &[],
                    std::slice::from_ref(&uri_c),
                    &[],
                );
            })
            .w(px(16.0))
            .h(px(16.0));
            let ov_txt = text(move || {
                let stashed = store
                    .stashed_media_staging
                    .with(|list| list.iter().map(|st| st.items.len()).sum::<usize>());
                let has_ov = store.overlay.with(Option::is_some);
                format!("overlay={has_ov};stashed={stashed}")
            });
            view().size_full().child(trigger).child(ov_txt)
        }

        let mut cfg = EngineConfig::new(windowed_root::<DirectUriPasteFixture>());
        cfg.viewport = Size::new(Points(640.0), Points(480.0));
        let mut app = Headless::start(cfg).expect("start DirectUriPasteFixture");
        app.wait_for("id:direct-uri-paste-trigger")
            .expect("trigger mounted");
        app.press("id:direct-uri-paste-trigger")
            .expect("paste local image URI");
        app.wait_for("text:overlay=false;stashed=1").expect(
            "pasted local image URI must stage directly into composer tray without confirm dialog",
        );
        let _ = std::fs::remove_file(&tmp_path);
    }
}
