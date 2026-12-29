use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// Maximum folder tree depth (0 = root, 1 = subfolder, 2 = sub-subfolder).
pub const NOTEBOOK_FOLDER_MAX_DEPTH: usize = 3;

/// Quiet Precision v5.0 mineral accent tints for Notebook folders.
/// Only the folder icon is tinted; folder rows remain calm ceramic surfaces.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NotebookFolderColor {
    Tide,
    Emerald,
    Amber,
    Violet,
    Terracotta,
    #[default]
    #[serde(other)]
    Neutral,
}

impl NotebookFolderColor {
    pub const ALL: &'static [Self] = &[
        Self::Neutral,
        Self::Tide,
        Self::Emerald,
        Self::Amber,
        Self::Violet,
        Self::Terracotta,
    ];
}

/// Decrypted zero-knowledge folder payload stored inside
/// `NotebookFolderDto.ciphertext_b64`. Never sent in plaintext to the server.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct FolderPlaintextPayload {
    pub name: String,
    #[serde(default)]
    pub color: NotebookFolderColor,
}

/// Decrypted document payload stored inside `NotebookNoteDto.ciphertext_b64`.
/// Never transmitted to or stored on the server in plaintext.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NotePlaintextPayload {
    pub title: String,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub blocks: Vec<NoteBlock>,
}

impl Default for NotePlaintextPayload {
    fn default() -> Self {
        Self {
            title: String::new(),
            tags: Vec::new(),
            blocks: vec![NoteBlock::Paragraph {
                id: format!("p_{}", Uuid::new_v4().simple()),
                text: String::new(),
            }],
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NoteBlock {
    Heading {
        id: String,
        level: u8,
        text: String,
    },
    Paragraph {
        id: String,
        text: String,
    },
    Todo {
        id: String,
        done: bool,
        text: String,
    },
    Callout {
        id: String,
        tone: String,
        title: String,
        text: String,
    },
    Code {
        id: String,
        lang: String,
        code: String,
    },
    Quote {
        id: String,
        author: String,
        channel_name: String,
        channel_id: Option<Uuid>,
        message_id: Option<Uuid>,
        time_label: String,
        text: String,
    },
    Images {
        id: String,
        layout: String,
        items: Vec<NoteImageItem>,
    },
    Divider {
        id: String,
    },
    /// Forward-compatible fallback preserving unrecognized future block types
    /// verbatim across decrypt/re-encrypt cycles (S4-6).
    Unknown(serde_json::Value),
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum KnownNoteBlockWire {
    Heading {
        id: String,
        #[serde(default = "default_h2_level")]
        level: u8,
        text: String,
    },
    Paragraph {
        id: String,
        text: String,
    },
    Todo {
        id: String,
        #[serde(default)]
        done: bool,
        text: String,
    },
    Callout {
        id: String,
        #[serde(default = "default_callout_tone")]
        tone: String,
        title: String,
        text: String,
    },
    Code {
        id: String,
        #[serde(default)]
        lang: String,
        code: String,
    },
    Quote {
        id: String,
        author: String,
        channel_name: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        channel_id: Option<Uuid>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        message_id: Option<Uuid>,
        time_label: String,
        text: String,
    },
    Images {
        id: String,
        #[serde(default = "default_images_layout")]
        layout: String,
        items: Vec<NoteImageItem>,
    },
    Divider {
        id: String,
    },
}

impl Serialize for NoteBlock {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Unknown(raw) => raw.serialize(serializer),
            Self::Heading { id, level, text } => KnownNoteBlockWire::Heading {
                id: id.clone(),
                level: *level,
                text: text.clone(),
            }
            .serialize(serializer),
            Self::Paragraph { id, text } => KnownNoteBlockWire::Paragraph {
                id: id.clone(),
                text: text.clone(),
            }
            .serialize(serializer),
            Self::Todo { id, done, text } => KnownNoteBlockWire::Todo {
                id: id.clone(),
                done: *done,
                text: text.clone(),
            }
            .serialize(serializer),
            Self::Callout {
                id,
                tone,
                title,
                text,
            } => KnownNoteBlockWire::Callout {
                id: id.clone(),
                tone: tone.clone(),
                title: title.clone(),
                text: text.clone(),
            }
            .serialize(serializer),
            Self::Code { id, lang, code } => KnownNoteBlockWire::Code {
                id: id.clone(),
                lang: lang.clone(),
                code: code.clone(),
            }
            .serialize(serializer),
            Self::Quote {
                id,
                author,
                channel_name,
                channel_id,
                message_id,
                time_label,
                text,
            } => KnownNoteBlockWire::Quote {
                id: id.clone(),
                author: author.clone(),
                channel_name: channel_name.clone(),
                channel_id: *channel_id,
                message_id: *message_id,
                time_label: time_label.clone(),
                text: text.clone(),
            }
            .serialize(serializer),
            Self::Images { id, layout, items } => KnownNoteBlockWire::Images {
                id: id.clone(),
                layout: layout.clone(),
                items: items.clone(),
            }
            .serialize(serializer),
            Self::Divider { id } => {
                KnownNoteBlockWire::Divider { id: id.clone() }.serialize(serializer)
            }
        }
    }
}

impl<'de> Deserialize<'de> for NoteBlock {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = serde_json::Value::deserialize(deserializer)?;
        let is_known = matches!(
            value.get("type").and_then(|v| v.as_str()),
            Some(
                "heading"
                    | "paragraph"
                    | "todo"
                    | "callout"
                    | "code"
                    | "quote"
                    | "images"
                    | "divider"
            )
        );
        if !is_known {
            return Ok(Self::Unknown(value));
        }
        let wire: KnownNoteBlockWire =
            serde_json::from_value(value).map_err(serde::de::Error::custom)?;
        Ok(match wire {
            KnownNoteBlockWire::Heading { id, level, text } => Self::Heading { id, level, text },
            KnownNoteBlockWire::Paragraph { id, text } => Self::Paragraph { id, text },
            KnownNoteBlockWire::Todo { id, done, text } => Self::Todo { id, done, text },
            KnownNoteBlockWire::Callout {
                id,
                tone,
                title,
                text,
            } => Self::Callout {
                id,
                tone,
                title,
                text,
            },
            KnownNoteBlockWire::Code { id, lang, code } => Self::Code { id, lang, code },
            KnownNoteBlockWire::Quote {
                id,
                author,
                channel_name,
                channel_id,
                message_id,
                time_label,
                text,
            } => Self::Quote {
                id,
                author,
                channel_name,
                channel_id,
                message_id,
                time_label,
                text,
            },
            KnownNoteBlockWire::Images { id, layout, items } => Self::Images { id, layout, items },
            KnownNoteBlockWire::Divider { id } => Self::Divider { id },
        })
    }
}

fn default_h2_level() -> u8 {
    2
}

fn default_callout_tone() -> String {
    "info".to_string()
}

fn default_images_layout() -> String {
    "single".to_string()
}

/// Encrypted image entry inside a note's `Images` block.
/// Both the original and thumbnail blobs are stored as opaque XChaCha20-Poly1305
/// ciphertext on the server, decrypted strictly in client RAM with `dek_b64`.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NoteImageItem {
    pub id: String,
    pub blob_id: Uuid,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thumb_blob_id: Option<Uuid>,
    pub nonce_b64: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thumb_nonce_b64: Option<String>,
    pub dek_b64: String,
    #[serde(default)]
    pub caption: String,
    pub width: u32,
    pub height: u32,
    pub size_bytes: u64,
    #[serde(default = "default_img_mime")]
    pub mime: String,
    /// Optional local inline preview bytes (base64 data URI) used for demo /
    /// unsynced local fixtures before server blob upload completes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub local_preview_b64: Option<String>,
    /// Optional original owning `note_id` whose AEAD AAD binds `blob_id` /
    /// `thumb_blob_id` (populated as a backward-compatible fallback on conflict
    /// copies if an image could not yet be re-encrypted under the copy's ID).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner_note_id: Option<Uuid>,
}

impl std::fmt::Debug for NoteImageItem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NoteImageItem")
            .field("id", &self.id)
            .field("blob_id", &self.blob_id)
            .field("thumb_blob_id", &self.thumb_blob_id)
            .field("dek_b64", &"[REDACTED]")
            .field("caption", &self.caption)
            .field("width", &self.width)
            .field("height", &self.height)
            .field("size_bytes", &self.size_bytes)
            .field("mime", &self.mime)
            .field(
                "local_preview_b64",
                &self.local_preview_b64.as_ref().map(|_| "[REDACTED]"),
            )
            .finish()
    }
}

impl Drop for NoteImageItem {
    fn drop(&mut self) {
        zeroize::Zeroize::zeroize(&mut self.dek_b64);
        if let Some(ref mut preview) = self.local_preview_b64 {
            zeroize::Zeroize::zeroize(preview);
        }
    }
}

fn default_img_mime() -> String {
    "image/png".to_string()
}

impl NoteBlock {
    pub fn id(&self) -> &str {
        match self {
            Self::Heading { id, .. }
            | Self::Paragraph { id, .. }
            | Self::Todo { id, .. }
            | Self::Callout { id, .. }
            | Self::Code { id, .. }
            | Self::Quote { id, .. }
            | Self::Images { id, .. }
            | Self::Divider { id } => id,
            Self::Unknown(raw) => raw.get("id").and_then(|v| v.as_str()).unwrap_or(""),
        }
    }
}

impl NotePlaintextPayload {
    pub fn todo_progress(&self) -> Option<(usize, usize)> {
        let mut total = 0usize;
        let mut done = 0usize;
        for b in &self.blocks {
            if let NoteBlock::Todo { done: d, .. } = b {
                total += 1;
                if *d {
                    done += 1;
                }
            }
        }
        (total > 0).then_some((done, total))
    }

    pub fn image_count(&self) -> usize {
        self.blocks
            .iter()
            .map(|b| match b {
                NoteBlock::Images { items, .. } => items.len(),
                _ => 0,
            })
            .sum()
    }

    pub fn word_count(&self) -> usize {
        let mut total = count_display_units(&self.title);
        for b in &self.blocks {
            total += match b {
                NoteBlock::Heading { text, .. }
                | NoteBlock::Paragraph { text, .. }
                | NoteBlock::Todo { text, .. }
                | NoteBlock::Quote { text, .. } => count_display_units(text),
                NoteBlock::Callout { title, text, .. } => {
                    count_display_units(title) + count_display_units(text)
                }
                NoteBlock::Code { code, .. } => count_display_units(code),
                NoteBlock::Images { items, .. } => {
                    items.iter().map(|i| count_display_units(&i.caption)).sum()
                }
                NoteBlock::Divider { .. } | NoteBlock::Unknown(_) => 0,
            };
        }
        total
    }

    pub fn snippet(&self) -> String {
        for b in &self.blocks {
            let candidate = match b {
                NoteBlock::Paragraph { text, .. }
                | NoteBlock::Todo { text, .. }
                | NoteBlock::Quote { text, .. } => text.trim(),
                NoteBlock::Callout { text, .. } => text.trim(),
                _ => "",
            };
            if !candidate.is_empty() {
                let clean = strip_inline_markdown_for_snippet(candidate);
                if !clean.is_empty() {
                    return clean.chars().take(96).collect();
                }
            }
        }
        for b in &self.blocks {
            if let NoteBlock::Heading { text, .. } = b {
                let t = strip_inline_markdown_for_snippet(text.trim());
                if !t.is_empty() {
                    return t.chars().take(96).collect();
                }
            }
        }
        String::new()
    }

    pub fn headings(&self) -> Vec<(String, String)> {
        self.blocks
            .iter()
            .filter_map(|b| match b {
                NoteBlock::Heading { id, text, .. } if !text.trim().is_empty() => {
                    Some((id.clone(), text.trim().to_string()))
                }
                _ => None,
            })
            .collect()
    }

    pub fn searchable_body(&self) -> String {
        let mut parts = Vec::new();
        for b in &self.blocks {
            match b {
                NoteBlock::Heading { text, .. }
                | NoteBlock::Paragraph { text, .. }
                | NoteBlock::Todo { text, .. }
                | NoteBlock::Quote { text, .. } => {
                    if !text.trim().is_empty() {
                        parts.push(text.as_str());
                    }
                }
                NoteBlock::Callout { title, text, .. } => {
                    if !title.trim().is_empty() {
                        parts.push(title.as_str());
                    }
                    if !text.trim().is_empty() {
                        parts.push(text.as_str());
                    }
                }
                NoteBlock::Code { code, .. } => {
                    if !code.trim().is_empty() {
                        parts.push(code.as_str());
                    }
                }
                NoteBlock::Images { items, .. } => {
                    for im in items {
                        if !im.caption.trim().is_empty() {
                            parts.push(im.caption.as_str());
                        }
                    }
                }
                NoteBlock::Divider { .. } | NoteBlock::Unknown(_) => {}
            }
        }
        parts.join("\n")
    }

    pub fn export_to_markdown(&self) -> String {
        self.serialize_markdown_inner(true)
    }

    /// Serializes the note into clean editable Markdown for Markdown Source Mode.
    /// Encrypted images use opaque `e2ee://<item.id>` references so `dek_b64`,
    /// `nonce_b64`, and server `blob_id` are never exposed in editable text.
    pub fn to_editable_markdown(&self) -> String {
        self.serialize_markdown_inner(false)
    }

    fn serialize_markdown_inner(&self, for_external_export: bool) -> String {
        let mut out = String::new();
        out.push_str("# ");
        out.push_str(self.title.trim());
        out.push_str("\n\n");
        if !self.tags.is_empty() {
            let formatted: Vec<String> = self
                .tags
                .iter()
                .map(|t| {
                    if t.chars().any(char::is_whitespace) {
                        format!("`{}`", t.replace('`', ""))
                    } else {
                        t.clone()
                    }
                })
                .collect();
            out.push_str(&formatted.join(" "));
            out.push_str("\n\n");
        }
        let mut prev_was_todo = false;
        for b in &self.blocks {
            if prev_was_todo && !matches!(b, NoteBlock::Todo { .. }) {
                out.push('\n');
            }
            prev_was_todo = false;
            match b {
                NoteBlock::Heading { level, text, .. } => {
                    let hashes = "#".repeat((*level).clamp(1, 6) as usize);
                    out.push_str(&format!("{hashes} {text}\n\n"));
                }
                NoteBlock::Paragraph { text, .. } => {
                    out.push_str(text);
                    out.push_str("\n\n");
                }
                NoteBlock::Todo { done, text, .. } => {
                    let mark = if *done { "x" } else { " " };
                    out.push_str(&format!("- [{mark}] {text}\n"));
                    prev_was_todo = true;
                }
                NoteBlock::Callout {
                    tone, title, text, ..
                } => {
                    let marker = if tone == "security" {
                        "[!SECURITY]"
                    } else {
                        "[!NOTE]"
                    };
                    out.push_str(&format!("> {marker} {title}\n"));
                    for line in text.lines() {
                        out.push_str(&format!("> {line}\n"));
                    }
                    out.push('\n');
                }
                NoteBlock::Code { lang, code, .. } => {
                    out.push_str(&format!(
                        "```{}\n{code}\n```\n\n",
                        lang.trim().to_ascii_lowercase()
                    ));
                }
                NoteBlock::Quote {
                    author,
                    channel_name,
                    time_label,
                    text,
                    ..
                } => {
                    if !author.trim().is_empty() {
                        let mut split = text.split('\n');
                        let first = split.next().unwrap_or("").trim_end_matches('\r');
                        out.push_str(&format!(
                            "> {author} ({channel_name} · {time_label}): {first}\n"
                        ));
                        for line in split {
                            let line = line.trim_end_matches('\r');
                            if line.is_empty() {
                                out.push_str(">\n");
                            } else {
                                out.push_str(&format!("> {line}\n"));
                            }
                        }
                        out.push('\n');
                    } else {
                        if !text.is_empty() {
                            for line in text.split('\n') {
                                let line = line.trim_end_matches('\r');
                                if line.is_empty() {
                                    out.push_str(">\n");
                                } else {
                                    out.push_str(&format!("> {line}\n"));
                                }
                            }
                        }
                        out.push('\n');
                    }
                }
                NoteBlock::Images { items, .. } => {
                    for im in items {
                        if for_external_export {
                            out.push_str(&format!(
                                "![{}](oarchat-encrypted-blob://{})\n\n",
                                im.caption, im.blob_id
                            ));
                        } else {
                            out.push_str(&format!("![{}](e2ee://{})\n\n", im.caption, im.id));
                        }
                    }
                }
                NoteBlock::Divider { .. } => {
                    out.push_str("---\n\n");
                }
                NoteBlock::Unknown(_) => {}
            }
        }
        out.trim_end().to_string()
    }

    /// Parses standard Markdown (or Markdown Source Mode edits) into structured
    /// `NotePlaintextPayload` blocks while preserving encrypted image keys/blobs
    /// (`e2ee://<item.id>`) and channel quote metadata from `existing`.
    pub fn from_markdown_preserving_images(raw_md: &str, existing: Option<&Self>) -> Self {
        Self::from_markdown_with_preserved(raw_md, existing, &std::collections::HashMap::new(), &[])
    }

    /// Parses Markdown using both `existing` AND session-scoped preserved image
    /// and quote vaults so cutting/pasting or temporarily breaking an
    /// `![caption](e2ee://<id>)` line mid-edit NEVER loses encrypted DEKs or
    /// channel quote jump metadata.
    pub fn from_markdown_with_preserved(
        raw_md: &str,
        existing: Option<&Self>,
        extra_images: &std::collections::HashMap<String, NoteImageItem>,
        extra_quotes: &[NoteBlock],
    ) -> Self {
        use std::collections::HashMap;

        let mut existing_images: HashMap<String, NoteImageItem> = extra_images.clone();
        let mut existing_quotes: Vec<NoteBlock> = extra_quotes.to_vec();
        if let Some(ex) = existing {
            for b in &ex.blocks {
                match b {
                    NoteBlock::Images { items, .. } => {
                        for im in items {
                            existing_images.insert(im.id.clone(), im.clone());
                            existing_images.insert(im.blob_id.to_string(), im.clone());
                        }
                    }
                    NoteBlock::Quote { .. } => existing_quotes.push(b.clone()),
                    _ => {}
                }
            }
        }
        let mut consumed_quotes = vec![false; existing_quotes.len()];

        let normalized = raw_md.replace("\r\n", "\n");
        let lines: Vec<&str> = normalized.lines().collect();
        let mut i = 0usize;
        let mut title = String::new();
        let mut tags: Vec<String> = Vec::new();
        let mut blocks: Vec<NoteBlock> = Vec::new();
        let mut block_seq = 0usize;
        let mut next_id = |prefix: &str| {
            block_seq += 1;
            format!("{prefix}_{block_seq}")
        };

        // Skip leading blank lines
        while i < lines.len() && lines[i].trim().is_empty() {
            i += 1;
        }
        // Optional H1 title line (`# Title` or explicit empty `#` / `# `)
        if i < lines.len() {
            let trimmed_start = lines[i].trim_start();
            if let Some(rest) = trimmed_start.strip_prefix("# ") {
                title = rest.trim().to_string();
                i += 1;
                while i < lines.len() && lines[i].trim().is_empty() {
                    i += 1;
                }
            } else if trimmed_start == "#" {
                i += 1;
                while i < lines.len() && lines[i].trim().is_empty() {
                    i += 1;
                }
            }
        }
        // Optional pure `#tag1 #tag2` (or `` `#tag with spaces` ``) line directly after title
        if i < lines.len()
            && let Some(parsed_tags) = parse_tag_line(lines[i].trim())
        {
            tags = parsed_tags;
            i += 1;
            while i < lines.len() && lines[i].trim().is_empty() {
                i += 1;
            }
        }

        let mut para_buf: Vec<String> = Vec::new();
        let flush_para = |buf: &mut Vec<String>,
                          out: &mut Vec<NoteBlock>,
                          mk_id: &mut dyn FnMut(&str) -> String| {
            if !buf.is_empty() {
                let text = buf.join("\n").trim_end().to_string();
                buf.clear();
                if !text.is_empty() {
                    out.push(NoteBlock::Paragraph {
                        id: mk_id("p"),
                        text,
                    });
                }
            }
        };

        while i < lines.len() {
            let line = lines[i];
            let trimmed = line.trim();

            if trimmed.is_empty() {
                flush_para(&mut para_buf, &mut blocks, &mut next_id);
                i += 1;
                continue;
            }

            // Fenced code block ```lang
            if let Some(fence_rest) = trimmed.strip_prefix("```") {
                flush_para(&mut para_buf, &mut blocks, &mut next_id);
                let lang = fence_rest.trim().to_string();
                let mut code_lines = Vec::new();
                i += 1;
                while i < lines.len() && !lines[i].trim_start().starts_with("```") {
                    code_lines.push(lines[i]);
                    i += 1;
                }
                if i < lines.len() {
                    i += 1; // consume closing fence
                }
                blocks.push(NoteBlock::Code {
                    id: next_id("code"),
                    lang: if lang.is_empty() {
                        "Text".to_string()
                    } else {
                        lang
                    },
                    code: code_lines.join("\n"),
                });
                continue;
            }

            // Divider --- / *** / ___
            if trimmed == "---" || trimmed == "***" || trimmed == "___" {
                flush_para(&mut para_buf, &mut blocks, &mut next_id);
                blocks.push(NoteBlock::Divider { id: next_id("div") });
                i += 1;
                continue;
            }

            // Headings (H1..H6 inside body)
            if let Some((level, htxt)) = parse_heading_line(trimmed) {
                flush_para(&mut para_buf, &mut blocks, &mut next_id);
                blocks.push(NoteBlock::Heading {
                    id: next_id("h"),
                    level,
                    text: htxt.to_string(),
                });
                i += 1;
                continue;
            }

            // Task list / Todo (- [ ] / - [x])
            if let Some((done, ttxt)) = parse_todo_line(trimmed) {
                flush_para(&mut para_buf, &mut blocks, &mut next_id);
                blocks.push(NoteBlock::Todo {
                    id: next_id("t"),
                    done,
                    text: ttxt.to_string(),
                });
                i += 1;
                continue;
            }

            // Encrypted image placeholder ![caption](e2ee://<id>)
            if let Some((caption, ref_id)) = parse_e2ee_image_line(trimmed)
                && let Some(orig) = existing_images.get(ref_id)
            {
                flush_para(&mut para_buf, &mut blocks, &mut next_id);
                let mut restored = orig.clone();
                restored.caption = caption.to_string();
                if let Some(NoteBlock::Images { layout, items, .. }) = blocks.last_mut()
                    && items.len() < 4
                {
                    items.push(restored);
                    if items.len() > 1 {
                        *layout = "cols-2".to_string();
                    }
                } else {
                    blocks.push(NoteBlock::Images {
                        id: next_id("imgb"),
                        layout: "single".to_string(),
                        items: vec![restored],
                    });
                }
                i += 1;
                continue;
            }

            // Blockquote / Callout (> ...)
            if let Some(q_first) = trimmed.strip_prefix("> ") {
                flush_para(&mut para_buf, &mut blocks, &mut next_id);
                let mut q_lines = vec![q_first.to_string()];
                i += 1;
                while i < lines.len() {
                    let lt = lines[i].trim();
                    if let Some(qr) = lt.strip_prefix("> ") {
                        q_lines.push(qr.to_string());
                        i += 1;
                    } else if lt == ">" {
                        q_lines.push(String::new());
                        i += 1;
                    } else {
                        break;
                    }
                }
                let first = q_lines[0].trim();
                if let Some(rest) = first
                    .strip_prefix("[!SECURITY]")
                    .or_else(|| first.strip_prefix("[!NOTE]"))
                    .or_else(|| first.strip_prefix("[!INFO]"))
                {
                    let tone = if first.starts_with("[!SECURITY]") {
                        "security"
                    } else {
                        "info"
                    };
                    let c_title = rest.trim().to_string();
                    let c_body = q_lines[1..].join("\n").trim().to_string();
                    blocks.push(NoteBlock::Callout {
                        id: next_id("c"),
                        tone: tone.to_string(),
                        title: if c_title.is_empty() {
                            "Note".to_string()
                        } else {
                            c_title
                        },
                        text: c_body,
                    });
                } else {
                    let joined = q_lines.join("\n");
                    // Preserve original channel jump metadata using prioritized
                    // matching and consumed-index tracking so multiple quotes
                    // from the same author & channel never cross-contaminate
                    // message_id / time_label.
                    let mut best: Option<(u8, usize, String)> = None;
                    for (q_idx, b) in existing_quotes.iter().enumerate() {
                        if consumed_quotes[q_idx] {
                            continue;
                        }
                        let NoteBlock::Quote {
                            author,
                            channel_name,
                            channel_id,
                            time_label,
                            text: old_txt,
                            ..
                        } = b
                        else {
                            continue;
                        };
                        if channel_id.is_none() && author.trim().is_empty() {
                            continue;
                        }
                        let full_prefix = format!("{author} ({channel_name} · {time_label}): ");
                        let full_prefix_trimmed =
                            format!("{author} ({channel_name} · {time_label}):");
                        let header_body: Option<&str> = if !author.trim().is_empty() {
                            if let Some(rest) = joined.strip_prefix(&full_prefix) {
                                Some(rest)
                            } else if joined == full_prefix_trimmed {
                                Some("")
                            } else {
                                joined
                                    .strip_prefix(&full_prefix_trimmed)
                                    .and_then(|rest| rest.strip_prefix('\n'))
                            }
                        } else {
                            None
                        };

                        let candidate: Option<(u8, String)> = if let Some(body) = header_body {
                            if body.trim() == old_txt.trim() {
                                Some((0, body.to_string()))
                            } else {
                                Some((1, body.to_string()))
                            }
                        } else if !old_txt.trim().is_empty()
                            && (joined.trim() == old_txt.trim() || joined.contains(old_txt.trim()))
                        {
                            let body = joined
                                .split_once("): ")
                                .map_or(joined.as_str(), |(_, rhs)| rhs)
                                .to_string();
                            Some((2, body))
                        } else if !author.trim().is_empty()
                            && joined.starts_with(&format!("{author} ({channel_name}"))
                        {
                            let body = joined
                                .split_once("): ")
                                .map_or(joined.as_str(), |(_, rhs)| rhs)
                                .to_string();
                            Some((3, body))
                        } else {
                            None
                        };

                        if let Some((tier, body)) = candidate
                            && best
                                .as_ref()
                                .is_none_or(|(best_tier, _, _)| tier < *best_tier)
                        {
                            best = Some((tier, q_idx, body));
                            if tier == 0 {
                                break;
                            }
                        }
                    }

                    let matched = best.and_then(|(_, q_idx, body)| {
                        consumed_quotes[q_idx] = true;
                        match &existing_quotes[q_idx] {
                            NoteBlock::Quote {
                                author,
                                channel_name,
                                channel_id,
                                message_id,
                                time_label,
                                ..
                            } => Some(NoteBlock::Quote {
                                id: next_id("q"),
                                author: author.clone(),
                                channel_name: channel_name.clone(),
                                channel_id: *channel_id,
                                message_id: *message_id,
                                time_label: time_label.clone(),
                                text: body,
                            }),
                            _ => None,
                        }
                    });
                    blocks.push(matched.unwrap_or_else(|| NoteBlock::Quote {
                        id: next_id("q"),
                        author: String::new(),
                        channel_name: String::new(),
                        channel_id: None,
                        message_id: None,
                        time_label: String::new(),
                        text: joined,
                    }));
                }
                continue;
            }

            para_buf.push(line.to_string());
            i += 1;
        }
        flush_para(&mut para_buf, &mut blocks, &mut next_id);

        if blocks.is_empty() {
            blocks.push(NoteBlock::Paragraph {
                id: next_id("p"),
                text: String::new(),
            });
        }

        Self {
            title,
            tags,
            blocks,
        }
    }
}

/// Live Markdown block shortcut detected while typing inside a Paragraph block.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LiveMarkdownTransform {
    Heading { level: u8, text: String },
    Todo { done: bool, text: String },
    Quote { text: String },
    Callout { text: String },
    Code { lang: String },
    Divider,
}

/// Detects Typora/Linear/Notion-style Markdown prefix triggers at the start of
/// a paragraph block (`# `, `## `, `### `, `- [ ] `, `- [x] `, `> `, `>! `,
/// `` ``` ``, `---`).
pub fn detect_live_markdown_block_trigger(input: &str) -> Option<LiveMarkdownTransform> {
    if let Some(rest) = input.strip_prefix("### ") {
        return Some(LiveMarkdownTransform::Heading {
            level: 3,
            text: rest.to_string(),
        });
    }
    if let Some(rest) = input.strip_prefix("## ") {
        return Some(LiveMarkdownTransform::Heading {
            level: 2,
            text: rest.to_string(),
        });
    }
    if let Some(rest) = input.strip_prefix("# ") {
        return Some(LiveMarkdownTransform::Heading {
            level: 1,
            text: rest.to_string(),
        });
    }
    if let Some(rest) = input
        .strip_prefix("- [ ] ")
        .or_else(|| input.strip_prefix("* [ ] "))
        .or_else(|| input.strip_prefix("[ ] "))
    {
        return Some(LiveMarkdownTransform::Todo {
            done: false,
            text: rest.to_string(),
        });
    }
    if let Some(rest) = input
        .strip_prefix("- [x] ")
        .or_else(|| input.strip_prefix("- [X] "))
        .or_else(|| input.strip_prefix("[x] "))
        .or_else(|| input.strip_prefix("[X] "))
    {
        return Some(LiveMarkdownTransform::Todo {
            done: true,
            text: rest.to_string(),
        });
    }
    if let Some(rest) = input
        .strip_prefix(">! ")
        .or_else(|| input.strip_prefix("::: "))
    {
        return Some(LiveMarkdownTransform::Callout {
            text: rest.to_string(),
        });
    }
    if let Some(rest) = input.strip_prefix("> ") {
        return Some(LiveMarkdownTransform::Quote {
            text: rest.to_string(),
        });
    }
    if let Some(rest) = input.strip_prefix("```")
        && (rest.ends_with(' ') || rest.ends_with('\n'))
    {
        let lang = rest.trim();
        return Some(LiveMarkdownTransform::Code {
            lang: if lang.is_empty() {
                "Rust".to_string()
            } else {
                lang.to_string()
            },
        });
    }
    if input == "--- " || input == "---\n" || input == "*** " || input == "***\n" {
        return Some(LiveMarkdownTransform::Divider);
    }
    None
}

/// Returns `true` when a paragraph contains inline or block Markdown syntax
/// worth rendering in a live preview strip below the editor (`**bold**`,
/// `` `code` ``, `[link](url)`, tables, lists, `~~strike~~`, `$$math$$`).
pub fn contains_rich_markdown(s: &str) -> bool {
    let t = s.trim();
    if t.is_empty() {
        return false;
    }
    if t.contains("**")
        || t.contains("__")
        || t.contains("~~")
        || t.contains('`')
        || t.contains("](")
        || t.contains("$$")
        || (t.contains('|') && (t.contains("|---") || t.contains("| ---")))
    {
        return true;
    }
    for line in t.lines() {
        let lt = line.trim_start();
        if lt.starts_with("- ") || lt.starts_with("* ") {
            return true;
        }
        let digits = lt.bytes().take_while(u8::is_ascii_digit).count();
        if digits > 0 && lt[digits..].starts_with(". ") {
            return true;
        }
    }
    false
}

fn strip_inline_markdown_for_snippet(raw: &str) -> String {
    // Bounded O(1)/linear-time snippet sanitizer safe on the UI thread even
    // for 2 MiB notes or adversarial unclosed `[` sequences.
    const MAX_OUT_CHARS: usize = 128;
    const MAX_SCAN_CHARS: usize = 4096;
    const MAX_LINK_LABEL_CHARS: usize = 256;
    const MAX_LINK_URL_CHARS: usize = 512;

    let mut out = String::with_capacity(MAX_OUT_CHARS);
    let mut out_chars = 0usize;
    let mut pending_space = false;

    let push_normalized =
        |c: char, out: &mut String, out_chars: &mut usize, pending_space: &mut bool| {
            if *out_chars >= MAX_OUT_CHARS {
                return;
            }
            if c.is_whitespace() {
                if !out.is_empty() {
                    *pending_space = true;
                }
                return;
            }
            if *pending_space {
                if *out_chars + 1 >= MAX_OUT_CHARS {
                    return;
                }
                out.push(' ');
                *out_chars += 1;
                *pending_space = false;
            }
            out.push(c);
            *out_chars += 1;
        };

    let bytes = raw.as_bytes();
    let mut pos = 0usize;
    let mut scanned_chars = 0usize;
    while pos < bytes.len() && out_chars < MAX_OUT_CHARS && scanned_chars < MAX_SCAN_CHARS {
        let rest = &raw[pos..];
        let Some(ch) = rest.chars().next() else {
            break;
        };
        let ch_len = ch.len_utf8();

        // Convert `[label](url)` or `![alt](url)` to plain `label` / `alt`
        // with strictly bounded lookahead (aborts on newline or nested `[`).
        let link_label_start = if ch == '[' {
            Some(pos + 1)
        } else if ch == '!' && rest.starts_with("![") {
            Some(pos + 2)
        } else {
            None
        };
        if let Some(label_start) = link_label_start {
            let label_slice = &raw[label_start..];
            let mut close_bracket = None;
            let mut label_steps = 0usize;
            for (rel_idx, lc) in label_slice.char_indices() {
                if lc == ']' {
                    close_bracket = Some(label_start + rel_idx);
                    break;
                }
                if lc == '[' || lc == '\n' || lc == '\r' || label_steps >= MAX_LINK_LABEL_CHARS {
                    break;
                }
                label_steps += 1;
            }
            if let Some(bracket_pos) = close_bracket
                && raw[bracket_pos..].starts_with("](")
            {
                let url_start = bracket_pos + 2;
                let url_slice = &raw[url_start..];
                let mut close_paren = None;
                let mut url_steps = 0usize;
                for (rel_idx, uc) in url_slice.char_indices() {
                    if uc == ')' {
                        close_paren = Some(url_start + rel_idx);
                        break;
                    }
                    if uc == '\n' || uc == '\r' || url_steps >= MAX_LINK_URL_CHARS {
                        break;
                    }
                    url_steps += 1;
                }
                if let Some(paren_pos) = close_paren {
                    for lc in raw[label_start..bracket_pos].chars() {
                        push_normalized(lc, &mut out, &mut out_chars, &mut pending_space);
                        if out_chars >= MAX_OUT_CHARS {
                            break;
                        }
                    }
                    scanned_chars += label_steps + url_steps + 3;
                    pos = paren_pos + 1;
                    continue;
                }
            }
        }

        // Strip formatting delimiters `**`, `__`, `~~`, `` ` ``
        if rest.starts_with("**") || rest.starts_with("__") || rest.starts_with("~~") {
            pos += 2;
            scanned_chars += 2;
            continue;
        }
        if ch == '`' {
            pos += 1;
            scanned_chars += 1;
            continue;
        }

        push_normalized(ch, &mut out, &mut out_chars, &mut pending_space);
        pos += ch_len;
        scanned_chars += 1;
    }
    out
}

fn parse_heading_line(trimmed: &str) -> Option<(u8, &str)> {
    let hashes = trimmed.bytes().take_while(|&b| b == b'#').count();
    if (1..=6).contains(&hashes) {
        let rest = &trimmed[hashes..];
        if let Some(txt) = rest.strip_prefix(' ') {
            return Some((hashes as u8, txt.trim()));
        }
    }
    None
}

fn parse_todo_line(trimmed: &str) -> Option<(bool, &str)> {
    if let Some(rest) = trimmed
        .strip_prefix("- [ ] ")
        .or_else(|| trimmed.strip_prefix("* [ ] "))
    {
        return Some((false, rest));
    }
    if let Some(rest) = trimmed
        .strip_prefix("- [x] ")
        .or_else(|| trimmed.strip_prefix("- [X] "))
        .or_else(|| trimmed.strip_prefix("* [x] "))
        .or_else(|| trimmed.strip_prefix("* [X] "))
    {
        return Some((true, rest));
    }
    None
}

fn parse_tag_line(trimmed: &str) -> Option<Vec<String>> {
    if trimmed.is_empty() {
        return None;
    }
    let mut tags = Vec::new();
    let bytes = trimmed.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        if bytes[i] == b'`' {
            let start = i + 1;
            let rel_end = trimmed[start..].find('`')?;
            let inner = trimmed[start..start + rel_end].trim();
            if !inner.starts_with('#') || inner.len() <= 1 || inner.starts_with("##") {
                return None;
            }
            tags.push(inner.to_string());
            i = start + rel_end + 1;
        } else {
            let start = i;
            while i < bytes.len() && !bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            let tok = &trimmed[start..i];
            if !tok.starts_with('#') || tok.len() <= 1 || tok.starts_with("##") {
                return None;
            }
            tags.push(tok.to_string());
        }
    }
    (!tags.is_empty()).then_some(tags)
}

fn parse_e2ee_image_line(trimmed: &str) -> Option<(&str, &str)> {
    let rest = trimmed.strip_prefix("![")?;
    let (caption, after) = rest.rsplit_once("](")?;
    let target = after.strip_suffix(')')?;
    let id = target
        .strip_prefix("e2ee://")
        .or_else(|| target.strip_prefix("oarchat-encrypted-blob://"))?;
    (!id.is_empty()).then_some((caption, id))
}

fn count_display_units(s: &str) -> usize {
    let mut cjk = 0usize;
    let mut in_ascii_word = false;
    let mut ascii_words = 0usize;
    for ch in s.chars() {
        if ('\u{4E00}'..='\u{9FFF}').contains(&ch)
            || ('\u{3400}'..='\u{4DBF}').contains(&ch)
            || ('\u{3040}'..='\u{30FF}').contains(&ch)
            || ('\u{AC00}'..='\u{D7AF}').contains(&ch)
        {
            cjk += 1;
            in_ascii_word = false;
        } else if ch.is_alphanumeric() {
            if !in_ascii_word {
                ascii_words += 1;
                in_ascii_word = true;
            }
        } else {
            in_ascii_word = false;
        }
    }
    cjk + ascii_words
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn markdown_roundtrip_preserves_encrypted_images_and_parses_blocks() {
        let img_blob = Uuid::new_v4();
        let thumb_blob = Uuid::new_v4();
        let original = NotePlaintextPayload {
            title: "Architecture Spec".into(),
            tags: vec!["#e2ee".into(), "#240hz".into()],
            blocks: vec![
                NoteBlock::Heading {
                    id: "h1".into(),
                    level: 2,
                    text: "Overview".into(),
                },
                NoteBlock::Paragraph {
                    id: "p1".into(),
                    text: "Supports **bold**, `inline code`, and [links](https://oarchat.io)."
                        .into(),
                },
                NoteBlock::Todo {
                    id: "t1".into(),
                    done: false,
                    text: "Verify live triggers".into(),
                },
                NoteBlock::Todo {
                    id: "t2".into(),
                    done: true,
                    text: "Ship E2EE".into(),
                },
                NoteBlock::Callout {
                    id: "c1".into(),
                    tone: "security".into(),
                    title: "Zero Knowledge".into(),
                    text: "All blobs encrypted locally.".into(),
                },
                NoteBlock::Code {
                    id: "code1".into(),
                    lang: "rust".into(),
                    code: "fn main() {\n    println!(\"ok\");\n}".into(),
                },
                NoteBlock::Images {
                    id: "imgb1".into(),
                    layout: "single".into(),
                    items: vec![NoteImageItem {
                        id: "im_secret_1".into(),
                        blob_id: img_blob,
                        thumb_blob_id: Some(thumb_blob),
                        nonce_b64: "NONCE_SECRET".into(),
                        thumb_nonce_b64: Some("THUMB_NONCE".into()),
                        dek_b64: "DEK_NEVER_EXPOSED".into(),
                        caption: "Old caption".into(),
                        width: 1200,
                        height: 800,
                        size_bytes: 4096,
                        mime: "image/png".into(),
                        local_preview_b64: None,
                        owner_note_id: None,
                    }],
                },
                NoteBlock::Divider { id: "d1".into() },
            ],
        };

        let md = original.to_editable_markdown();
        assert!(
            !md.contains("DEK_NEVER_EXPOSED") && !md.contains("NONCE_SECRET"),
            "editable markdown must never expose encryption keys or nonces"
        );
        assert!(md.contains("![Old caption](e2ee://im_secret_1)"));

        let edited_md = md.replace("Old caption", "Updated diagram caption");
        let parsed =
            NotePlaintextPayload::from_markdown_preserving_images(&edited_md, Some(&original));
        assert_eq!(parsed.title, "Architecture Spec");
        assert_eq!(parsed.tags, vec!["#e2ee", "#240hz"]);
        let restored_img = parsed
            .blocks
            .iter()
            .find_map(|b| match b {
                NoteBlock::Images { items, .. } => items.first(),
                _ => None,
            })
            .expect("encrypted image preserved across markdown edit");
        assert_eq!(restored_img.blob_id, img_blob);
        assert_eq!(restored_img.dek_b64, "DEK_NEVER_EXPOSED");
        assert_eq!(restored_img.caption, "Updated diagram caption");
    }

    #[test]
    fn live_markdown_triggers_detect_headings_todos_quotes_callouts_code_and_divider() {
        assert_eq!(
            detect_live_markdown_block_trigger("## Roadmap"),
            Some(LiveMarkdownTransform::Heading {
                level: 2,
                text: "Roadmap".into()
            })
        );
        assert_eq!(
            detect_live_markdown_block_trigger("- [ ] Ship 240Hz"),
            Some(LiveMarkdownTransform::Todo {
                done: false,
                text: "Ship 240Hz".into()
            })
        );
        assert_eq!(
            detect_live_markdown_block_trigger("- [x] Done"),
            Some(LiveMarkdownTransform::Todo {
                done: true,
                text: "Done".into()
            })
        );
        assert_eq!(
            detect_live_markdown_block_trigger("> Quoted"),
            Some(LiveMarkdownTransform::Quote {
                text: "Quoted".into()
            })
        );
        assert_eq!(
            detect_live_markdown_block_trigger(">! Important"),
            Some(LiveMarkdownTransform::Callout {
                text: "Important".into()
            })
        );
        assert_eq!(
            detect_live_markdown_block_trigger("```rust "),
            Some(LiveMarkdownTransform::Code {
                lang: "rust".into()
            })
        );
        assert_eq!(
            detect_live_markdown_block_trigger("--- "),
            Some(LiveMarkdownTransform::Divider)
        );
        assert_eq!(detect_live_markdown_block_trigger("Plain text"), None);
    }

    #[test]
    fn preserved_image_vault_recovers_encrypted_image_after_cut_and_paste_mid_edit() {
        let img_blob = Uuid::new_v4();
        let im = NoteImageItem {
            id: "im_cut_1".into(),
            blob_id: img_blob,
            thumb_blob_id: None,
            nonce_b64: "NONCE_KEEP".into(),
            thumb_nonce_b64: None,
            dek_b64: "DEK_KEEP".into(),
            caption: "System Diagram".into(),
            width: 800,
            height: 600,
            size_bytes: 2048,
            mime: "image/png".into(),
            local_preview_b64: None,
            owner_note_id: None,
        };
        let mut vault = std::collections::HashMap::new();
        vault.insert(im.id.clone(), im.clone());
        vault.insert(im.blob_id.to_string(), im);

        let initial = NotePlaintextPayload {
            title: "Cut Test".into(),
            tags: Vec::new(),
            blocks: vec![NoteBlock::Images {
                id: "imgb_1".into(),
                layout: "single".into(),
                items: vec![vault.get("im_cut_1").unwrap().clone()],
            }],
        };

        // Step 1: User cuts the image line (`Cmd+X`) -> temporary payload has 0 images
        let after_cut = NotePlaintextPayload::from_markdown_with_preserved(
            "# Cut Test\n\nMoving image below...",
            Some(&initial),
            &vault,
            &[],
        );
        assert_eq!(after_cut.image_count(), 0);

        // Step 2: User pastes the image line back (`Cmd+V`) -> DEK & blob MUST recover intact!
        let after_paste = NotePlaintextPayload::from_markdown_with_preserved(
            "# Cut Test\n\nMoving image below...\n\n![Renamed Diagram](e2ee://im_cut_1)",
            Some(&after_cut),
            &vault,
            &[],
        );
        assert_eq!(after_paste.image_count(), 1);
        let recovered = after_paste
            .blocks
            .iter()
            .find_map(|b| match b {
                NoteBlock::Images { items, .. } => items.first(),
                _ => None,
            })
            .expect("image recovered from preserved vault after cut/paste");
        assert_eq!(recovered.blob_id, img_blob);
        assert_eq!(recovered.dek_b64, "DEK_KEEP");
        assert_eq!(recovered.nonce_b64, "NONCE_KEEP");
        assert_eq!(recovered.caption, "Renamed Diagram");
    }

    #[test]
    fn contains_rich_markdown_and_clean_snippets_work() {
        assert!(!contains_rich_markdown("Just plain prose text."));
        assert!(contains_rich_markdown("Has **bold** word"));
        assert!(contains_rich_markdown("Has `inline_code`"));
        assert!(contains_rich_markdown("[OarChat](https://oarchat.io)"));
        assert!(contains_rich_markdown(
            "| A | B |\n| --- | --- |\n| 1 | 2 |"
        ));
        assert!(contains_rich_markdown("- Bullet item"));
        assert!(contains_rich_markdown("1. Ordered item"));

        let note = NotePlaintextPayload {
            title: "T".into(),
            tags: Vec::new(),
            blocks: vec![NoteBlock::Paragraph {
                id: "p1".into(),
                text: "See **Quiet Precision** and [Spec](https://oarchat.io/spec) with `240Hz`."
                    .into(),
            }],
        };
        assert_eq!(note.snippet(), "See Quiet Precision and Spec with 240Hz.");
    }

    #[test]
    fn markdown_roundtrip_handles_cleared_title_spaced_tags_empty_quote_and_bracket_caption() {
        let img_blob = Uuid::new_v4();
        let im = NoteImageItem {
            id: "im_br_1".into(),
            blob_id: img_blob,
            thumb_blob_id: None,
            nonce_b64: "NONCE_B".into(),
            thumb_nonce_b64: None,
            dek_b64: "SUPER_SECRET_DEK".into(),
            caption: "diagram [v2](draft) preview".into(),
            width: 640,
            height: 480,
            size_bytes: 1024,
            mime: "image/png".into(),
            local_preview_b64: Some("data:image/png;base64,SECRET".into()),
            owner_note_id: None,
        };
        // Debug redacts DEK and preview bytes
        let dbg = format!("{im:?}");
        assert!(!dbg.contains("SUPER_SECRET_DEK"));
        assert!(!dbg.contains("data:image/png;base64,SECRET"));

        let original = NotePlaintextPayload {
            title: "Initial Title".into(),
            tags: vec!["#Design System".into(), "#e2ee".into()],
            blocks: vec![
                NoteBlock::Quote {
                    id: "q_empty".into(),
                    author: String::new(),
                    channel_name: String::new(),
                    channel_id: None,
                    message_id: None,
                    time_label: String::new(),
                    text: String::new(),
                },
                NoteBlock::Quote {
                    id: "q_plain".into(),
                    author: String::new(),
                    channel_name: String::new(),
                    channel_id: None,
                    message_id: None,
                    time_label: String::new(),
                    text: "A regular markdown quote".into(),
                },
                NoteBlock::Images {
                    id: "imgb_1".into(),
                    layout: "single".into(),
                    items: vec![im],
                },
            ],
        };

        let md = original.to_editable_markdown();
        assert!(md.contains("`#Design System` #e2ee"));
        let parsed = NotePlaintextPayload::from_markdown_preserving_images(&md, Some(&original));
        assert_eq!(parsed.tags, vec!["#Design System", "#e2ee"]);
        assert_eq!(parsed.image_count(), 1);
        let parsed_img = parsed
            .blocks
            .iter()
            .find_map(|b| match b {
                NoteBlock::Images { items, .. } => items.first(),
                _ => None,
            })
            .expect("image with ]( in caption preserved");
        assert_eq!(parsed_img.caption, "diagram [v2](draft) preview");

        // Clearing title in source mode MUST NOT resurrect previous title
        let cleared_title_md = md.replacen("# Initial Title", "# ", 1);
        let cleared = NotePlaintextPayload::from_markdown_preserving_images(
            &cleared_title_md,
            Some(&original),
        );
        assert!(
            cleared.title.is_empty(),
            "cleared title in source mode must stay empty, got {:?}",
            cleared.title
        );

        // An empty channel quote with metadata must NOT hijack subsequent plain quotes!
        let with_empty_channel_quote = NotePlaintextPayload {
            title: "Q".into(),
            tags: Vec::new(),
            blocks: vec![NoteBlock::Quote {
                id: "q_ch".into(),
                author: "Alice".into(),
                channel_name: "#general".into(),
                channel_id: Some(Uuid::new_v4()),
                message_id: Some(Uuid::new_v4()),
                time_label: "10:00".into(),
                text: String::new(),
            }],
        };
        let plain_q = NotePlaintextPayload::from_markdown_preserving_images(
            "# Q\n\n> Brand new unrelated quote",
            Some(&with_empty_channel_quote),
        );
        match &plain_q.blocks[0] {
            NoteBlock::Quote {
                author, channel_id, ..
            } => {
                assert!(author.is_empty());
                assert!(channel_id.is_none());
            }
            other => panic!("expected Quote, got {other:?}"),
        }
    }

    #[test]
    fn multiline_channel_quotes_and_same_author_metadata_roundtrip_losslessly() {
        let ch_id = Uuid::new_v4();
        let msg1 = Uuid::new_v4();
        let msg2 = Uuid::new_v4();
        let original = NotePlaintextPayload {
            title: "Clipped Thread".into(),
            tags: Vec::new(),
            blocks: vec![
                NoteBlock::Quote {
                    id: "q1".into(),
                    author: "Alice".into(),
                    channel_name: "#general".into(),
                    channel_id: Some(ch_id),
                    message_id: Some(msg1),
                    time_label: "10:00".into(),
                    text: "Line one\n\n# Not a heading\n- [ ] Not a todo".into(),
                },
                NoteBlock::Quote {
                    id: "q2".into(),
                    author: "Alice".into(),
                    channel_name: "#general".into(),
                    channel_id: Some(ch_id),
                    message_id: Some(msg2),
                    time_label: "10:05".into(),
                    text: "Second message\nwith second line".into(),
                },
            ],
        };

        let md = original.to_editable_markdown();
        assert!(md.contains(
            "> Alice (#general · 10:00): Line one\n>\n> # Not a heading\n> - [ ] Not a todo\n"
        ));
        assert!(md.contains("> Alice (#general · 10:05): Second message\n> with second line"));

        let parsed = NotePlaintextPayload::from_markdown_preserving_images(&md, Some(&original));
        assert_eq!(
            parsed.blocks.len(),
            2,
            "must not split multiline quote into extra blocks"
        );
        match (&parsed.blocks[0], &parsed.blocks[1]) {
            (
                NoteBlock::Quote {
                    message_id: m1,
                    time_label: t1,
                    text: txt1,
                    ..
                },
                NoteBlock::Quote {
                    message_id: m2,
                    time_label: t2,
                    text: txt2,
                    ..
                },
            ) => {
                assert_eq!(*m1, Some(msg1));
                assert_eq!(t1, "10:00");
                assert_eq!(txt1, "Line one\n\n# Not a heading\n- [ ] Not a todo");
                assert_eq!(*m2, Some(msg2));
                assert_eq!(t2, "10:05");
                assert_eq!(txt2, "Second message\nwith second line");
            }
            other => panic!("expected two Quote blocks, got {other:?}"),
        }

        // Reordering quotes in source mode still preserves each quote's own message_id & time_label
        let reordered_md = "# Clipped Thread\n\n> Alice (#general · 10:05): Second message edited\n\n> Alice (#general · 10:00): Line one\n";
        let reordered =
            NotePlaintextPayload::from_markdown_preserving_images(reordered_md, Some(&original));
        match (&reordered.blocks[0], &reordered.blocks[1]) {
            (
                NoteBlock::Quote {
                    message_id: m_first,
                    time_label: t_first,
                    text: txt_first,
                    ..
                },
                NoteBlock::Quote {
                    message_id: m_second,
                    time_label: t_second,
                    ..
                },
            ) => {
                assert_eq!(*m_first, Some(msg2));
                assert_eq!(t_first, "10:05");
                assert_eq!(txt_first, "Second message edited");
                assert_eq!(*m_second, Some(msg1));
                assert_eq!(t_second, "10:00");
            }
            other => panic!("expected two reordered Quote blocks, got {other:?}"),
        }
    }

    #[test]
    fn snippet_sanitizer_stays_linear_on_adversarial_unclosed_brackets() {
        let pathological = "[".repeat(100_000);
        let note = NotePlaintextPayload {
            title: "Perf".into(),
            tags: Vec::new(),
            blocks: vec![NoteBlock::Paragraph {
                id: "p1".into(),
                text: pathological,
            }],
        };
        let snip = note.snippet();
        assert_eq!(snip.chars().count(), 96);
        assert!(snip.chars().all(|c| c == '['));
    }

    #[test]
    fn s4_6_folder_color_and_note_block_preserve_forward_compatibility() {
        // Unknown folder color falls back to Neutral while Neutral still serializes as "neutral".
        let folder: FolderPlaintextPayload =
            serde_json::from_str(r#"{"name":"Future","color":"ultraviolet_v9"}"#)
                .expect("unknown folder color must deserialize safely");
        assert_eq!(folder.color, NotebookFolderColor::Neutral);
        assert_eq!(
            serde_json::to_string(&NotebookFolderColor::Neutral).unwrap(),
            "\"neutral\""
        );

        // Unknown future NoteBlock roundtrips verbatim without data loss alongside known blocks.
        let raw_future = serde_json::json!({
            "type": "table_v2",
            "id": "tbl_42",
            "columns": ["Metric", "Value"],
            "rows": [["Latency", 4]]
        });
        let raw_note = serde_json::json!({
            "title": "Forward Compat",
            "tags": ["#v2"],
            "blocks": [
                {"type": "paragraph", "id": "p1", "text": "Hello"},
                raw_future
            ]
        });
        let parsed: NotePlaintextPayload =
            serde_json::from_value(raw_note.clone()).expect("deserialize with unknown block");
        assert_eq!(parsed.blocks.len(), 2);
        assert_eq!(parsed.blocks[1].id(), "tbl_42");
        assert!(matches!(parsed.blocks[1], NoteBlock::Unknown(_)));

        let reencoded = serde_json::to_value(&parsed).expect("re-serialize payload");
        assert_eq!(reencoded["blocks"][1], raw_future);
    }
}
