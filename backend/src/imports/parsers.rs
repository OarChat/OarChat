//! Safe pure-Rust archive extractors (ZIP, TAR.GZ, OARENC1), SSRF URL validator,
//! and spec-compliant parsers for all 6 supported migration sources:
//! Slack, Mattermost, Zulip, Rocket.Chat, Discord (DiscordChatExporter), and OarChat.

use anyhow::{Context, Result, bail, ensure};
use chrono::{DateTime, TimeZone, Utc};
use flate2::read::{DeflateDecoder, GzDecoder};
use serde::Deserialize;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::Read;
use std::net::IpAddr;
use std::sync::Arc;

use crate::exports::{
    ExportManifest, ExportedChannel, ExportedFile, ExportedMessage, ExportedPin, ExportedReaction,
    ExportedUser, decrypt_archive_with_limit, encrypted_archive_plaintext_len,
    is_encrypted_archive,
};

pub const MAX_ARCHIVE_ENTRIES: usize = 100_000;
pub const MAX_SINGLE_ENTRY_BYTES: u64 = 128 * 1024 * 1024;
pub const MAX_TOTAL_UNCOMPRESSED_BYTES: u64 = 1024 * 1024 * 1024;
pub const MAX_COMPRESSION_RATIO: u64 = 100;
/// Stricter bounds for online HTTP archive uploads so compressed uploads cannot
/// amplify in-RAM decompression past the process `import_memory_budget`.
pub const MAX_ONLINE_SINGLE_ENTRY_BYTES: u64 = 32 * 1024 * 1024;
pub const MAX_ONLINE_UNCOMPRESSED_BYTES: u64 = 128 * 1024 * 1024;
pub const MAX_ONLINE_COMPRESSION_RATIO: u64 = 25;
pub const MAX_ONLINE_RETAINED_BYTES: u64 = 128 * 1024 * 1024;
pub const MAX_ONLINE_MESSAGES: usize = 200_000;
pub const MAX_ONLINE_USERS: usize = 50_000;
pub const MAX_ONLINE_CHANNELS: usize = 10_000;
pub const MAX_ONLINE_FILES: usize = 50_000;
const MAX_JSON_NESTING_DEPTH: usize = 64;
const BUDGET_BATCH_BYTES: u64 = 64 * 1024;
pub const MAX_REMOTE_ATTACHMENT_URL_BYTES: usize = 2048;
const MAX_EMOJI_SHORTCODE_BYTES: usize = 128;
const MAX_REACTIONS_PER_MESSAGE: usize = 1_000;
const MAX_USERS_PER_REACTION: usize = 500;
const MAX_SLACK_MENTION_NAME_BYTES: usize = 128;
const MAX_SLACK_MRKDWN_TOKENS: usize = 4_096;
const MAX_SLACK_MRKDWN_OUTPUT_BYTES: usize = 2 * 1024 * 1024;
const MAX_SOURCE_INSTANCE_ID_BYTES: usize = 128;

fn truncate_utf8_bytes(s: &str, max_bytes: usize) -> &str {
    if s.len() <= max_bytes {
        return s;
    }
    let mut end = max_bytes;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

#[derive(Clone)]
pub struct ArchiveReadLimits {
    pub max_single_entry_bytes: u64,
    pub max_total_uncompressed_bytes: u64,
    pub max_compression_ratio: u64,
    pub max_retained_bytes: u64,
    pub max_messages: usize,
    pub max_users: usize,
    pub max_channels: usize,
    pub max_files: usize,
    pub memory_budget: Option<Arc<crate::state::SpoolBudget>>,
}

impl std::fmt::Debug for ArchiveReadLimits {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ArchiveReadLimits")
            .field("max_single_entry_bytes", &self.max_single_entry_bytes)
            .field(
                "max_total_uncompressed_bytes",
                &self.max_total_uncompressed_bytes,
            )
            .field("max_compression_ratio", &self.max_compression_ratio)
            .field("max_retained_bytes", &self.max_retained_bytes)
            .field("max_messages", &self.max_messages)
            .field("has_memory_budget", &self.memory_budget.is_some())
            .finish()
    }
}

impl Default for ArchiveReadLimits {
    fn default() -> Self {
        Self {
            max_single_entry_bytes: MAX_SINGLE_ENTRY_BYTES,
            max_total_uncompressed_bytes: MAX_TOTAL_UNCOMPRESSED_BYTES,
            max_compression_ratio: MAX_COMPRESSION_RATIO,
            max_retained_bytes: u64::MAX,
            max_messages: usize::MAX,
            max_users: usize::MAX,
            max_channels: usize::MAX,
            max_files: usize::MAX,
            memory_budget: None,
        }
    }
}

impl ArchiveReadLimits {
    pub fn online(budget: Arc<crate::state::SpoolBudget>) -> Self {
        Self {
            max_single_entry_bytes: MAX_ONLINE_SINGLE_ENTRY_BYTES,
            max_total_uncompressed_bytes: MAX_ONLINE_UNCOMPRESSED_BYTES,
            max_compression_ratio: MAX_ONLINE_COMPRESSION_RATIO,
            max_retained_bytes: MAX_ONLINE_RETAINED_BYTES,
            max_messages: MAX_ONLINE_MESSAGES,
            max_users: MAX_ONLINE_USERS,
            max_channels: MAX_ONLINE_CHANNELS,
            max_files: MAX_ONLINE_FILES,
            memory_budget: Some(budget),
        }
    }

    fn reserve_bytes(
        &self,
        bytes: u64,
        guards: &mut Vec<crate::state::SpoolReservation>,
    ) -> Result<()> {
        if bytes == 0 {
            return Ok(());
        }
        if let Some(ref budget) = self.memory_budget {
            let g = budget.try_reserve(bytes).ok_or_else(|| {
                anyhow::anyhow!(
                    "import_memory_budget_exceeded: decompressed archive exceeded process memory budget"
                )
            })?;
            guards.push(g);
        }
        Ok(())
    }

    fn new_temp_accountant(&self) -> MemoryAccountant {
        MemoryAccountant::new(self.memory_budget.clone(), self.max_retained_bytes)
    }

    fn new_retained_accountant(&self) -> MemoryAccountant {
        MemoryAccountant::new(self.memory_budget.clone(), self.max_retained_bytes)
    }

    /// Deserializes a JSON slice into `serde_json::Value` while charging **actual Rust heap
    /// footprint per scalar/array/object node live** inside `serde_json` (blocking tiny-element
    /// amplification bombs such as `[0,0,...]` or `[{},{},...]` immediately during parsing).
    fn parse_json_value_budgeted(
        &self,
        data: &[u8],
        label: &str,
    ) -> Result<(Value, MemoryAccountant)> {
        ensure!(
            data.len() as u64 <= self.max_single_entry_bytes,
            "archive_bomb_detected: JSON payload `{label}` ({} bytes) exceeds single-entry limit ({} bytes)",
            data.len(),
            self.max_single_entry_bytes
        );
        let mut acc = self.new_temp_accountant();
        let mut de = serde_json::Deserializer::from_slice(data);
        let val = serde::de::DeserializeSeed::deserialize(
            BudgetedValueSeed {
                acc: &mut acc,
                depth: 0,
            },
            &mut de,
        )
        .map_err(|e| anyhow::anyhow!("invalid JSON in `{label}`: {e}"))?;
        de.end()
            .map_err(|e| anyhow::anyhow!("trailing data in JSON `{label}`: {e}"))?;
        acc.flush()?;
        Ok((val, acc))
    }

    fn parse_json_array_budgeted(
        &self,
        data: &[u8],
        label: &str,
    ) -> Result<(Vec<Value>, MemoryAccountant)> {
        let (val, acc) = self.parse_json_value_budgeted(data, label)?;
        match val {
            Value::Array(arr) => Ok((arr, acc)),
            _ => bail!("invalid JSON in `{label}`: expected JSON array"),
        }
    }

    fn parse_json_str_budgeted(
        &self,
        text: &str,
        label: &str,
    ) -> Result<(Value, MemoryAccountant)> {
        self.parse_json_value_budgeted(text.as_bytes(), label)
    }
}

fn is_fatal_parse_limit_err(err: &anyhow::Error) -> bool {
    let msg = err.to_string();
    msg.contains("import_memory_budget_exceeded")
        || msg.contains(ONLINE_LIMIT_ERR_PREFIX)
        || msg.contains("archive_bomb_detected")
}

/// Error-message prefix for **fixed** per-archive online-import limits (record counts, retained
/// IR size). Unlike `import_memory_budget_exceeded` (transient process-wide `SpoolBudget`
/// contention), retrying can never succeed, so callers map it to a non-retryable 4xx.
pub(crate) const ONLINE_LIMIT_ERR_PREFIX: &str = "import_archive_too_large_for_online";

/// Returns `true` when a parse error is caused by a fixed online-import limit (permanent).
pub(crate) fn is_online_limit_err_msg(msg: &str) -> bool {
    msg.contains(ONLINE_LIMIT_ERR_PREFIX)
}

/// Live batched heap-memory accountant backed by the process-wide `SpoolBudget`.
/// Flushes in `<= 64 KiB` (or smaller if budget is tighter) increments so allocation bombs
/// abort immediately before heap memory can amplify past budget.
struct MemoryAccountant {
    budget: Option<Arc<crate::state::SpoolBudget>>,
    max_bytes: u64,
    batch_bytes: u64,
    charged_total: u64,
    retained_blob_bytes: u64,
    seen_blob_ptrs: HashSet<usize>,
    pending: u64,
    guards: Vec<crate::state::SpoolReservation>,
}

impl MemoryAccountant {
    fn new(budget: Option<Arc<crate::state::SpoolBudget>>, max_bytes: u64) -> Self {
        let batch_bytes = budget
            .as_ref()
            .map(|b| (b.max_bytes() / 8).clamp(4096, BUDGET_BATCH_BYTES))
            .unwrap_or(BUDGET_BATCH_BYTES);
        Self {
            budget,
            max_bytes,
            batch_bytes,
            charged_total: 0,
            retained_blob_bytes: 0,
            seen_blob_ptrs: HashSet::new(),
            pending: 0,
            guards: Vec::new(),
        }
    }

    fn used_local_bytes(&self) -> u64 {
        self.charged_total.saturating_add(self.retained_blob_bytes)
    }

    fn global_remaining_bytes(&self) -> Option<u64> {
        self.budget.as_ref().map(|b| {
            b.max_bytes()
                .saturating_sub(b.used_bytes().saturating_add(self.pending))
        })
    }

    /// Checks live retained-byte cap and `SpoolBudget` headroom BEFORE allocating per-record
    /// sub-structures (e.g., reaction arrays or map keys) without double-charging.
    fn ensure_headroom(&self, additional: u64) -> Result<()> {
        if additional == 0 {
            return Ok(());
        }
        let projected = self
            .charged_total
            .saturating_add(self.retained_blob_bytes)
            .saturating_add(additional);
        if projected > self.max_bytes {
            bail!(
                "import_archive_too_large_for_online: parsed archive memory ({projected} bytes) exceeded online limit ({} bytes)",
                self.max_bytes
            );
        }
        if let Some(ref b) = self.budget {
            let used = b.used_bytes().saturating_add(self.pending);
            if used.saturating_add(additional) > b.max_bytes() {
                bail!(
                    "import_memory_budget_exceeded: parsed archive exceeded process memory budget"
                );
            }
        }
        Ok(())
    }

    fn charge(&mut self, bytes: u64) -> Result<()> {
        if bytes == 0 {
            return Ok(());
        }
        let next = self.charged_total.saturating_add(bytes);
        let total_retained = next.saturating_add(self.retained_blob_bytes);
        if total_retained > self.max_bytes {
            bail!(
                "import_archive_too_large_for_online: parsed archive memory ({total_retained} bytes) exceeded online limit ({} bytes)",
                self.max_bytes
            );
        }
        self.charged_total = next;
        self.pending = self.pending.saturating_add(bytes);
        if self.pending >= self.batch_bytes {
            self.flush()?;
        }
        Ok(())
    }

    /// Accounts for a shared `Arc<[u8]>` attachment blob cloned from the extracted archive
    /// without double-charging `SpoolBudget` while the extraction guards are still alive.
    /// Ownership of the extraction reservation is atomically transferred/shrunk in
    /// `into_archive_guards_with_extraction`.
    fn charge_shared_blob(&mut self, blob: &Arc<[u8]>) -> Result<()> {
        if blob.is_empty() {
            return Ok(());
        }
        let ptr = Arc::as_ptr(blob) as *const u8 as usize;
        if !self.seen_blob_ptrs.insert(ptr) {
            return Ok(());
        }
        let next_blobs = self.retained_blob_bytes.saturating_add(blob.len() as u64);
        let total_retained = self.charged_total.saturating_add(next_blobs);
        if total_retained > self.max_bytes {
            bail!(
                "import_archive_too_large_for_online: parsed archive memory ({total_retained} bytes) exceeded online limit ({} bytes)",
                self.max_bytes
            );
        }
        self.retained_blob_bytes = next_blobs;
        Ok(())
    }

    fn flush(&mut self) -> Result<()> {
        if self.pending == 0 {
            return Ok(());
        }
        let amt = self.pending;
        if let Some(ref b) = self.budget {
            let g = b.try_reserve(amt).ok_or_else(|| {
                anyhow::anyhow!(
                    "import_memory_budget_exceeded: parsed archive exceeded process memory budget"
                )
            })?;
            self.guards.push(g);
        }
        self.pending = 0;
        Ok(())
    }

    fn into_archive_guards_with_extraction(
        mut self,
        extraction_guards: Vec<crate::state::SpoolReservation>,
    ) -> Result<ArchiveMemoryGuards> {
        self.flush()?;
        let mut remaining_blob_bytes = self.retained_blob_bytes;
        let mut kept_guards = Vec::new();
        for mut g in extraction_guards {
            let have = g.reserved_bytes();
            if remaining_blob_bytes == 0 {
                drop(g);
            } else if have <= remaining_blob_bytes {
                remaining_blob_bytes -= have;
                kept_guards.push(g);
            } else {
                g.shrink_to(remaining_blob_bytes);
                remaining_blob_bytes = 0;
                kept_guards.push(g);
            }
        }
        if remaining_blob_bytes > 0
            && let Some(ref b) = self.budget
        {
            let g = b.try_reserve(remaining_blob_bytes).ok_or_else(|| {
                anyhow::anyhow!(
                    "import_memory_budget_exceeded: parsed archive exceeded process memory budget"
                )
            })?;
            kept_guards.push(g);
        }
        kept_guards.extend(self.guards);
        Ok(ArchiveMemoryGuards(Arc::new(kept_guards)))
    }
}

// Conservative per-node heap accounting for `serde_json::Value` on 64-bit targets:
// - `Value` enum is 24 bytes; `Vec` doubling gives up to 2x slot footprint (48 bytes/element).
// - `serde_json::Map` (`BTreeMap<String, Value>`) allocates key String + node links (~112 bytes/entry).
const JSON_VALUE_SLOT_BYTES: u64 = (std::mem::size_of::<Value>() as u64).saturating_mul(2);
const JSON_MAP_ENTRY_BYTES: u64 = (std::mem::size_of::<(String, Value)>() as u64) + 64;

struct BudgetedValueSeed<'a> {
    acc: &'a mut MemoryAccountant,
    depth: usize,
}

impl<'de> serde::de::DeserializeSeed<'de> for BudgetedValueSeed<'_> {
    type Value = Value;

    fn deserialize<D>(self, deserializer: D) -> std::result::Result<Value, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        deserializer.deserialize_any(BudgetedValueVisitor {
            acc: self.acc,
            depth: self.depth,
        })
    }
}

struct BudgetedValueVisitor<'a> {
    acc: &'a mut MemoryAccountant,
    depth: usize,
}

impl<'de> serde::de::Visitor<'de> for BudgetedValueVisitor<'_> {
    type Value = Value;

    fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("any valid JSON value")
    }

    fn visit_bool<E: serde::de::Error>(self, v: bool) -> std::result::Result<Value, E> {
        self.acc.charge(JSON_VALUE_SLOT_BYTES).map_err(E::custom)?;
        Ok(Value::Bool(v))
    }

    fn visit_i64<E: serde::de::Error>(self, v: i64) -> std::result::Result<Value, E> {
        self.acc.charge(JSON_VALUE_SLOT_BYTES).map_err(E::custom)?;
        Ok(Value::Number(v.into()))
    }

    fn visit_u64<E: serde::de::Error>(self, v: u64) -> std::result::Result<Value, E> {
        self.acc.charge(JSON_VALUE_SLOT_BYTES).map_err(E::custom)?;
        Ok(Value::Number(v.into()))
    }

    fn visit_f64<E: serde::de::Error>(self, v: f64) -> std::result::Result<Value, E> {
        self.acc.charge(JSON_VALUE_SLOT_BYTES).map_err(E::custom)?;
        Ok(serde_json::Number::from_f64(v)
            .map(Value::Number)
            .unwrap_or(Value::Null))
    }

    fn visit_str<E: serde::de::Error>(self, v: &str) -> std::result::Result<Value, E> {
        self.acc
            .charge(
                JSON_VALUE_SLOT_BYTES
                    .saturating_add(v.len() as u64)
                    .saturating_add(24),
            )
            .map_err(E::custom)?;
        Ok(Value::String(v.to_string()))
    }

    fn visit_string<E: serde::de::Error>(self, v: String) -> std::result::Result<Value, E> {
        self.acc
            .charge(
                JSON_VALUE_SLOT_BYTES
                    .saturating_add(v.capacity() as u64)
                    .saturating_add(24),
            )
            .map_err(E::custom)?;
        Ok(Value::String(v))
    }

    fn visit_none<E: serde::de::Error>(self) -> std::result::Result<Value, E> {
        self.acc.charge(JSON_VALUE_SLOT_BYTES).map_err(E::custom)?;
        Ok(Value::Null)
    }

    fn visit_unit<E: serde::de::Error>(self) -> std::result::Result<Value, E> {
        self.acc.charge(JSON_VALUE_SLOT_BYTES).map_err(E::custom)?;
        Ok(Value::Null)
    }

    fn visit_seq<A: serde::de::SeqAccess<'de>>(
        self,
        mut seq: A,
    ) -> std::result::Result<Value, A::Error> {
        if self.depth >= MAX_JSON_NESTING_DEPTH {
            return Err(serde::de::Error::custom(
                "archive_bomb_detected: JSON nesting depth exceeded maximum limit",
            ));
        }
        self.acc
            .charge(JSON_VALUE_SLOT_BYTES.saturating_add(24))
            .map_err(serde::de::Error::custom)?;
        let mut out = Vec::new();
        while let Some(elem) = seq.next_element_seed(BudgetedValueSeed {
            acc: self.acc,
            depth: self.depth + 1,
        })? {
            out.push(elem);
        }
        Ok(Value::Array(out))
    }

    fn visit_map<A: serde::de::MapAccess<'de>>(
        self,
        mut map: A,
    ) -> std::result::Result<Value, A::Error> {
        if self.depth >= MAX_JSON_NESTING_DEPTH {
            return Err(serde::de::Error::custom(
                "archive_bomb_detected: JSON nesting depth exceeded maximum limit",
            ));
        }
        self.acc
            .charge(JSON_VALUE_SLOT_BYTES.saturating_add(64))
            .map_err(serde::de::Error::custom)?;
        let mut out = serde_json::Map::new();
        while let Some(k) = map.next_key::<String>()? {
            self.acc
                .charge(JSON_MAP_ENTRY_BYTES.saturating_add(k.capacity() as u64))
                .map_err(serde::de::Error::custom)?;
            let v = map.next_value_seed(BudgetedValueSeed {
                acc: self.acc,
                depth: self.depth + 1,
            })?;
            out.insert(k, v);
        }
        Ok(Value::Object(out))
    }
}

#[derive(Clone, Default)]
pub(crate) struct ArchiveMemoryGuards(Arc<Vec<crate::state::SpoolReservation>>);

impl std::fmt::Debug for ArchiveMemoryGuards {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("ArchiveMemoryGuards")
            .field(&self.0.len())
            .finish()
    }
}

fn estimate_json_value_bytes(v: &Value) -> u64 {
    match v {
        Value::Null | Value::Bool(_) | Value::Number(_) => JSON_VALUE_SLOT_BYTES,
        Value::String(s) => JSON_VALUE_SLOT_BYTES.saturating_add(s.len() as u64 + 24),
        Value::Array(xs) => xs.iter().fold(JSON_VALUE_SLOT_BYTES + 24, |acc, x| {
            acc.saturating_add(estimate_json_value_bytes(x))
        }),
        Value::Object(m) => m.iter().fold(JSON_VALUE_SLOT_BYTES + 64, |acc, (k, val)| {
            acc.saturating_add(JSON_MAP_ENTRY_BYTES)
                .saturating_add(k.len() as u64)
                .saturating_add(estimate_json_value_bytes(val))
        }),
    }
}

fn estimate_team_bytes(t: &NormalizedTeam) -> u64 {
    (std::mem::size_of::<NormalizedTeam>() as u64)
        .saturating_add(64)
        .saturating_add(t.name.len() as u64)
        .saturating_add(t.display_name.len() as u64)
}

fn estimate_category_bytes(c: &NormalizedCategory) -> u64 {
    (std::mem::size_of::<NormalizedCategory>() as u64)
        .saturating_add(64)
        .saturating_add(c.source_id.len() as u64)
        .saturating_add(c.name.len() as u64)
}

/// Caps reaction count and checks retained/process memory headroom BEFORE cloning the emoji
/// or user identifier for each reaction user (F-46e7e3abff).
fn push_reaction_budgeted(
    reactions: &mut Vec<NormalizedReaction>,
    user_id: &str,
    emoji: &str,
    created_at: DateTime<Utc>,
    rx_bytes_acc: &mut u64,
    retained_acc: &MemoryAccountant,
) -> Result<bool> {
    if emoji.is_empty() || reactions.len() >= MAX_REACTIONS_PER_MESSAGE {
        return Ok(false);
    }
    let entry_bytes = (std::mem::size_of::<NormalizedReaction>() as u64)
        .saturating_add(48)
        .saturating_add(user_id.len() as u64)
        .saturating_add(emoji.len() as u64);
    let next_bytes = rx_bytes_acc.saturating_add(entry_bytes);
    retained_acc.ensure_headroom(next_bytes)?;
    *rx_bytes_acc = next_bytes;
    reactions.push(NormalizedReaction {
        user_source_id: user_id.to_string(),
        emoji: emoji.to_string(),
        created_at,
    });
    Ok(true)
}

fn estimate_user_bytes(u: &NormalizedUser) -> u64 {
    (std::mem::size_of::<NormalizedUser>() as u64)
        .saturating_add(128)
        .saturating_add(u.source_id.len() as u64)
        .saturating_add(u.username.len() as u64)
        .saturating_add(u.display_name.len() as u64)
        .saturating_add(u.email.as_deref().map_or(0, str::len) as u64)
        .saturating_add(u.title.as_deref().map_or(0, str::len) as u64)
        .saturating_add(u.role.len() as u64)
}

fn estimate_channel_bytes(c: &NormalizedChannel) -> u64 {
    let members_bytes: u64 = c
        .member_source_ids
        .iter()
        .map(|s| 32u64.saturating_add(s.len() as u64))
        .sum();
    (std::mem::size_of::<NormalizedChannel>() as u64)
        .saturating_add(128)
        .saturating_add(c.source_id.len() as u64)
        .saturating_add(c.team_name.as_deref().map_or(0, str::len) as u64)
        .saturating_add(c.name.len() as u64)
        .saturating_add(c.topic.len() as u64)
        .saturating_add(c.kind.len() as u64)
        .saturating_add(c.category_name.as_deref().map_or(0, str::len) as u64)
        .saturating_add(c.creator_source_id.as_deref().map_or(0, str::len) as u64)
        .saturating_add(c.dm_key.as_deref().map_or(0, str::len) as u64)
        .saturating_add(members_bytes)
}

fn estimate_file_metadata_bytes(f: &NormalizedFile) -> u64 {
    (std::mem::size_of::<NormalizedFile>() as u64)
        .saturating_add(128)
        .saturating_add(f.source_id.len() as u64)
        .saturating_add(f.uploader_source_id.as_deref().map_or(0, str::len) as u64)
        .saturating_add(f.name.len() as u64)
        .saturating_add(f.mime.len() as u64)
        .saturating_add(f.remote_url.as_deref().map_or(0, str::len) as u64)
}

fn estimate_message_bytes(m: &NormalizedMessage) -> u64 {
    let mentions_bytes: u64 = m
        .mention_source_user_ids
        .iter()
        .map(|s| 32u64.saturating_add(s.len() as u64))
        .sum();
    let att_bytes: u64 = m
        .attachments
        .iter()
        .map(|a| {
            (std::mem::size_of::<NormalizedAttachmentRef>() as u64)
                .saturating_add(48)
                .saturating_add(a.file_source_id.len() as u64)
                .saturating_add(a.name.len() as u64)
        })
        .sum();
    let rx_bytes: u64 = m
        .reactions
        .iter()
        .map(|r| {
            (std::mem::size_of::<NormalizedReaction>() as u64)
                .saturating_add(48)
                .saturating_add(r.user_source_id.len() as u64)
                .saturating_add(r.emoji.len() as u64)
        })
        .sum();
    let extra_bytes: u64 = m.extra_body.as_ref().map_or(0, |map| {
        map.iter().fold(64u64, |acc, (k, v)| {
            acc.saturating_add(JSON_MAP_ENTRY_BYTES)
                .saturating_add(k.len() as u64)
                .saturating_add(estimate_json_value_bytes(v))
        })
    });
    (std::mem::size_of::<NormalizedMessage>() as u64)
        .saturating_add(192)
        .saturating_add(m.source_id.len() as u64)
        .saturating_add(m.channel_source_id.len() as u64)
        .saturating_add(m.parent_source_id.as_deref().map_or(0, str::len) as u64)
        .saturating_add(m.sender_source_id.len() as u64)
        .saturating_add(m.text.len() as u64)
        .saturating_add(m.pinned_by_source_id.as_deref().map_or(0, str::len) as u64)
        .saturating_add(mentions_bytes)
        .saturating_add(att_bytes)
        .saturating_add(rx_bytes)
        .saturating_add(extra_bytes)
}

// ============================================================================
// Unified Intermediate Representation (NormalizedArchive)
// ============================================================================

#[derive(Debug, Clone)]
pub struct NormalizedTeam {
    pub name: String,
    pub display_name: String,
}

#[derive(Debug, Clone)]
pub struct NormalizedUser {
    pub source_id: String,
    pub username: String,
    pub display_name: String,
    pub email: Option<String>,
    pub title: Option<String>,
    pub role: String,
    pub deactivated: bool,
    pub is_member: bool,
}

#[derive(Debug, Clone)]
pub struct NormalizedCategory {
    pub source_id: String,
    pub name: String,
}

#[derive(Debug, Clone)]
pub struct NormalizedChannel {
    pub source_id: String,
    pub team_name: Option<String>,
    pub name: String,
    pub topic: String,
    /// `public` | `private` | `direct`
    pub kind: String,
    /// True when the source format reliably guarantees public vs private visibility
    /// (false for Discord guild exports that omit `VIEW_CHANNEL` role overwrites).
    pub visibility_verified: bool,
    pub category_name: Option<String>,
    pub archived: bool,
    pub creator_source_id: Option<String>,
    pub member_source_ids: Vec<String>,
    pub dm_key: Option<String>,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone)]
pub struct NormalizedReaction {
    pub user_source_id: String,
    pub emoji: String,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone)]
pub struct NormalizedAttachmentRef {
    pub file_source_id: String,
    pub name: String,
}

#[derive(Debug, Clone)]
pub struct NormalizedMessage {
    pub source_id: String,
    pub channel_source_id: String,
    pub parent_source_id: Option<String>,
    pub sender_source_id: String,
    pub text: String,
    pub mention_source_user_ids: Vec<String>,
    pub mention_all: bool,
    pub attachments: Vec<NormalizedAttachmentRef>,
    pub reactions: Vec<NormalizedReaction>,
    pub pinned: bool,
    pub pinned_by_source_id: Option<String>,
    /// Optional structured body fields preserved from native OarChat archives
    /// (`blocks`, `reply_to`, `sender_name`).
    pub extra_body: Option<serde_json::Map<String, Value>>,
    pub created_at: DateTime<Utc>,
    pub edited_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone)]
pub struct NormalizedFile {
    pub source_id: String,
    pub uploader_source_id: Option<String>,
    pub name: String,
    pub mime: String,
    pub size: i64,
    pub bytes: Option<Arc<[u8]>>,
    pub remote_url: Option<String>,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Default)]
pub struct NormalizedArchive {
    pub source: String,
    /// Stable identifier of the originating source workspace / realm / guild / server
    /// so independent instances with overlapping local IDs do not silently collide on import.
    pub source_instance_id: String,
    pub teams: Vec<NormalizedTeam>,
    pub users: Vec<NormalizedUser>,
    pub categories: Vec<NormalizedCategory>,
    pub channels: Vec<NormalizedChannel>,
    pub messages: Vec<NormalizedMessage>,
    pub files: Vec<NormalizedFile>,
    pub encrypted: bool,
    pub warnings: Vec<String>,
    /// Live memory-budget reservations covering all accumulated IR records & retained
    /// file blobs for the entire lifetime of this `NormalizedArchive`.
    pub(crate) _memory_guards: ArchiveMemoryGuards,
}

const MAX_ARCHIVE_WARNINGS: usize = 500;
const MAX_WARNING_CHARS: usize = 512;

impl NormalizedArchive {
    fn push_warning_bounded(&mut self, msg: String, acc: &mut MemoryAccountant) -> Result<()> {
        if self.warnings.len() < MAX_ARCHIVE_WARNINGS {
            let cleaned: String = msg
                .chars()
                .filter(|c| !c.is_control() || *c == ' ')
                .take(MAX_WARNING_CHARS)
                .collect();
            acc.charge(cleaned.len() as u64 + 32)?;
            self.warnings.push(cleaned);
        } else if self.warnings.len() == MAX_ARCHIVE_WARNINGS {
            let notice =
                format!("Additional warnings truncated after {MAX_ARCHIVE_WARNINGS} entries.");
            acc.charge(notice.len() as u64 + 32)?;
            self.warnings.push(notice);
        }
        Ok(())
    }

    fn push_team_budgeted(
        &mut self,
        team: NormalizedTeam,
        limits: &ArchiveReadLimits,
        acc: &mut MemoryAccountant,
    ) -> Result<()> {
        ensure!(
            self.teams.len() < limits.max_channels,
            "import_archive_too_large_for_online: archive team count exceeded online limit ({})",
            limits.max_channels
        );
        acc.charge(estimate_team_bytes(&team))?;
        self.teams.push(team);
        Ok(())
    }

    fn push_category_budgeted(
        &mut self,
        category: NormalizedCategory,
        limits: &ArchiveReadLimits,
        acc: &mut MemoryAccountant,
    ) -> Result<()> {
        ensure!(
            self.categories.len() < limits.max_channels,
            "import_archive_too_large_for_online: archive category count exceeded online limit ({})",
            limits.max_channels
        );
        acc.charge(estimate_category_bytes(&category))?;
        self.categories.push(category);
        Ok(())
    }

    /// Stores a bounded, memory-budgeted `source_instance_id`, hashing oversized attacker-supplied
    /// identifiers into a fixed-length deterministic digest (F-dc922e1330).
    fn set_source_instance_id_budgeted(
        &mut self,
        raw: String,
        acc: &mut MemoryAccountant,
    ) -> Result<()> {
        let bounded = if raw.len() <= MAX_SOURCE_INSTANCE_ID_BYTES {
            raw
        } else {
            let digest = hex::encode(Sha256::digest(raw.as_bytes()));
            format!("h:{}", &digest[..32])
        };
        acc.charge(32u64.saturating_add(bounded.len() as u64))?;
        self.source_instance_id = bounded;
        Ok(())
    }

    fn push_user_budgeted(
        &mut self,
        user: NormalizedUser,
        limits: &ArchiveReadLimits,
        acc: &mut MemoryAccountant,
    ) -> Result<()> {
        ensure!(
            self.users.len() < limits.max_users,
            "import_archive_too_large_for_online: archive user count exceeded online limit ({})",
            limits.max_users
        );
        acc.charge(estimate_user_bytes(&user))?;
        self.users.push(user);
        Ok(())
    }

    fn push_channel_budgeted(
        &mut self,
        channel: NormalizedChannel,
        limits: &ArchiveReadLimits,
        acc: &mut MemoryAccountant,
    ) -> Result<()> {
        ensure!(
            self.channels.len() < limits.max_channels,
            "import_archive_too_large_for_online: archive channel count exceeded online limit ({})",
            limits.max_channels
        );
        acc.charge(estimate_channel_bytes(&channel))?;
        self.channels.push(channel);
        Ok(())
    }

    fn push_file_budgeted(
        &mut self,
        file: NormalizedFile,
        limits: &ArchiveReadLimits,
        acc: &mut MemoryAccountant,
    ) -> Result<()> {
        ensure!(
            self.files.len() < limits.max_files,
            "import_archive_too_large_for_online: archive file count exceeded online limit ({})",
            limits.max_files
        );
        acc.charge(estimate_file_metadata_bytes(&file))?;
        if let Some(ref blob) = file.bytes {
            acc.charge_shared_blob(blob)?;
        }
        self.files.push(file);
        Ok(())
    }

    fn push_message_budgeted(
        &mut self,
        msg: NormalizedMessage,
        limits: &ArchiveReadLimits,
        acc: &mut MemoryAccountant,
    ) -> Result<()> {
        ensure!(
            self.messages.len() < limits.max_messages,
            "import_archive_too_large_for_online: archive message count exceeded online limit ({})",
            limits.max_messages
        );
        acc.charge(estimate_message_bytes(&msg))?;
        self.messages.push(msg);
        Ok(())
    }

    fn finish_budget(
        mut self,
        acc: MemoryAccountant,
        extraction_guards: Vec<crate::state::SpoolReservation>,
    ) -> Result<Self> {
        self._memory_guards = acc.into_archive_guards_with_extraction(extraction_guards)?;
        Ok(self)
    }
}

#[derive(Debug, Clone, Default)]
pub struct ParseOptions {
    pub team_filter: Option<String>,
    /// `thread` | `flat` (Zulip topic mapping)
    pub zulip_topic_mode: Option<String>,
    pub passphrase: Option<String>,
    /// When true and OarChat archive is encrypted with no passphrase supplied,
    /// return a placeholder preview with `encrypted = true` instead of erroring.
    pub allow_encrypted_preview_without_passphrase: bool,
    pub limits: ArchiveReadLimits,
}

// ============================================================================
// Security Guards: Path Sanitization, Safe ZIP/TAR.GZ Extractors, SSRF Guard
// ============================================================================

pub fn sanitize_archive_path(raw: &str) -> Result<String> {
    ensure!(!raw.contains('\0'), "archive path contains NUL byte");
    let normalized = raw.replace('\\', "/");
    let trimmed = normalized.trim_start_matches("./");
    ensure!(
        !trimmed.starts_with('/') && !trimmed.contains(':'),
        "unsafe absolute or drive-prefixed archive path: `{raw}`"
    );
    let mut parts = Vec::new();
    for seg in trimmed.split('/') {
        if seg.is_empty() || seg == "." {
            continue;
        }
        ensure!(
            seg != "..",
            "path traversal (`..`) rejected in archive entry: `{raw}`"
        );
        parts.push(seg);
    }
    Ok(parts.join("/"))
}

pub fn is_forbidden_ip(ip: IpAddr) -> bool {
    crate::net_guard::is_forbidden_ip(ip)
}

/// Validates a remote attachment download URL (e.g., Slack `url_private_download`)
/// against SSRF: enforces HTTPS on port 443 only, blocks credentials, blocks
/// localhost/internal hostnames, and blocks all private/loopback/link-local/NAT64/metadata IPs.
pub fn validate_remote_attachment_url(raw_url: &str) -> Result<reqwest::Url> {
    let trimmed = raw_url.trim();
    ensure!(
        !trimmed.is_empty() && trimmed.len() <= MAX_REMOTE_ATTACHMENT_URL_BYTES,
        "attachment URL exceeds maximum allowed length ({MAX_REMOTE_ATTACHMENT_URL_BYTES} bytes)"
    );
    let url =
        reqwest::Url::parse(trimmed).map_err(|_| anyhow::anyhow!("invalid attachment URL"))?;
    ensure!(
        url.scheme() == "https",
        "SSRF policy blocks non-HTTPS attachment URL scheme `{}`",
        url.scheme()
    );
    ensure!(
        url.port().is_none() || url.port() == Some(443),
        "SSRF policy blocks non-443 port in attachment URL"
    );
    ensure!(
        url.username().is_empty() && url.password().is_none(),
        "SSRF policy blocks credentials in attachment URL"
    );
    let host = url
        .host_str()
        .context("attachment URL missing host")?
        .trim_end_matches('.')
        .to_ascii_lowercase();
    ensure!(
        !host.is_empty()
            && !crate::net_guard::is_blocked_internal_hostname(&host)
            && host != "localhost"
            && !host.ends_with(".localhost")
            && !host.ends_with(".local")
            && !host.ends_with(".internal")
            && !host.ends_with(".home.arpa")
            && host != "metadata.google.internal",
        "SSRF policy blocks internal/local host `{host}`"
    );
    let host_unbracketed = host.trim_start_matches('[').trim_end_matches(']');
    if let Ok(ip) = host_unbracketed.parse::<IpAddr>() {
        ensure!(
            !is_forbidden_ip(ip),
            "SSRF policy blocks private/loopback/metadata IP `{ip}`"
        );
    }
    Ok(url)
}

fn read_u16_le(buf: &[u8], off: usize) -> Result<u16> {
    let b: [u8; 2] = buf
        .get(off..off + 2)
        .context("truncated zip u16")?
        .try_into()?;
    Ok(u16::from_le_bytes(b))
}

fn read_u32_le(buf: &[u8], off: usize) -> Result<u32> {
    let b: [u8; 4] = buf
        .get(off..off + 4)
        .context("truncated zip u32")?
        .try_into()?;
    Ok(u32::from_le_bytes(b))
}

fn read_u64_le(buf: &[u8], off: usize) -> Result<u64> {
    let b: [u8; 8] = buf
        .get(off..off + 8)
        .context("truncated zip u64")?
        .try_into()?;
    Ok(u64::from_le_bytes(b))
}

/// Safe pure-Rust PKZIP reader parsing the Central Directory (supports ZIP64 and
/// data descriptors / streaming ZIPs produced by Slack, Mattermost, Rocket.Chat,
/// DiscordChatExporter). Enforces strict path traversal, non-overlapping local
/// ranges (`zbsm` defense), and per-entry + archive-wide decompression bomb limits.
pub type ExtractedArchiveEntries = (
    BTreeMap<String, Arc<[u8]>>,
    Vec<crate::state::SpoolReservation>,
);

pub fn read_zip_safe(bytes: &[u8]) -> Result<BTreeMap<String, Arc<[u8]>>> {
    Ok(read_zip_safe_with_limits(bytes, &ArchiveReadLimits::default())?.0)
}

pub fn read_zip_safe_with_limits(
    bytes: &[u8],
    limits: &ArchiveReadLimits,
) -> Result<ExtractedArchiveEntries> {
    let mut mem_guards = Vec::new();
    ensure!(bytes.len() >= 22, "invalid zip archive (too short)");
    let min_eocd = bytes.len().saturating_sub(22 + 65_535);
    let mut eocd_off = None;
    let mut pos = bytes.len() - 22;
    loop {
        if read_u32_le(bytes, pos)? == 0x0605_4b50 {
            let comment_len = read_u16_le(bytes, pos + 20)? as usize;
            if pos + 22 + comment_len == bytes.len() {
                eocd_off = Some(pos);
                break;
            }
        }
        if pos == min_eocd {
            break;
        }
        pos -= 1;
    }
    let eocd = eocd_off.context("invalid zip archive (missing EOCD record)")?;
    let mut entry_count = read_u16_le(bytes, eocd + 10)? as u64;
    let mut cd_size = read_u32_le(bytes, eocd + 12)? as u64;
    let mut cd_off = read_u32_le(bytes, eocd + 16)? as u64;

    // Resolve ZIP64 EOCD Locator + ZIP64 EOCD when 32-bit/16-bit fields saturate.
    if (entry_count == 0xFFFF || cd_size == 0xFFFF_FFFF || cd_off == 0xFFFF_FFFF)
        && eocd >= 20
        && read_u32_le(bytes, eocd - 20)? == 0x0706_4b50
    {
        let z64_off = usize::try_from(read_u64_le(bytes, eocd - 12)?)
            .context("zip64 EOCD offset overflow")?;
        ensure!(
            z64_off.checked_add(56).is_some_and(|e| e <= bytes.len())
                && read_u32_le(bytes, z64_off)? == 0x0606_4b50,
            "invalid zip64 EOCD record"
        );
        if entry_count == 0xFFFF {
            entry_count = read_u64_le(bytes, z64_off + 32)?;
        }
        if cd_size == 0xFFFF_FFFF {
            cd_size = read_u64_le(bytes, z64_off + 40)?;
        }
        if cd_off == 0xFFFF_FFFF {
            cd_off = read_u64_le(bytes, z64_off + 48)?;
        }
    }

    ensure!(
        entry_count <= MAX_ARCHIVE_ENTRIES as u64,
        "zip archive exceeds max entry limit ({MAX_ARCHIVE_ENTRIES})"
    );
    let entry_count = entry_count as usize;
    let cd_off = usize::try_from(cd_off).context("zip central directory offset overflow")?;
    let cd_size = usize::try_from(cd_size).context("zip central directory size overflow")?;
    ensure!(
        cd_off
            .checked_add(cd_size)
            .is_some_and(|e| e <= bytes.len()),
        "corrupted zip central directory bounds"
    );

    let mut out: BTreeMap<String, Arc<[u8]>> = BTreeMap::new();
    let mut used_ranges: BTreeMap<usize, usize> = BTreeMap::new();
    let mut cursor = cd_off;
    let mut total_uncompressed: u64 = 0;

    for _ in 0..entry_count {
        ensure!(
            cursor + 46 <= cd_off + cd_size,
            "truncated zip central directory entry"
        );
        ensure!(
            read_u32_le(bytes, cursor)? == 0x0201_4b50,
            "invalid zip central directory signature"
        );
        let method = read_u16_le(bytes, cursor + 10)?;
        let expected_crc = read_u32_le(bytes, cursor + 16)?;
        let mut comp_size = read_u32_le(bytes, cursor + 20)? as u64;
        let mut uncomp_size = read_u32_le(bytes, cursor + 24)? as u64;
        let name_len = read_u16_le(bytes, cursor + 28)? as usize;
        let extra_len = read_u16_le(bytes, cursor + 30)? as usize;
        let comment_len = read_u16_le(bytes, cursor + 32)? as usize;
        let mut local_off = read_u32_le(bytes, cursor + 42)? as u64;

        let name_end = cursor + 46 + name_len;
        let extra_end = name_end
            .checked_add(extra_len)
            .context("zip extra field overflow")?;
        let next_cursor = extra_end
            .checked_add(comment_len)
            .context("zip comment field overflow")?;
        ensure!(
            next_cursor <= cd_off + cd_size,
            "truncated zip central directory entry tail"
        );
        let raw_name = std::str::from_utf8(&bytes[cursor + 46..name_end])
            .context("non-UTF8 filename in zip archive")?;

        // Parse ZIP64 Extended Information Extra Field (0x0001) when needed.
        if uncomp_size == 0xFFFF_FFFF || comp_size == 0xFFFF_FFFF || local_off == 0xFFFF_FFFF {
            let mut ex = name_end;
            while ex + 4 <= extra_end {
                let hdr_id = read_u16_le(bytes, ex)?;
                let hdr_sz = read_u16_le(bytes, ex + 2)? as usize;
                let data_p = ex + 4;
                if data_p + hdr_sz > extra_end {
                    break;
                }
                if hdr_id == 0x0001 {
                    let mut p = data_p;
                    if uncomp_size == 0xFFFF_FFFF && p + 8 <= data_p + hdr_sz {
                        uncomp_size = read_u64_le(bytes, p)?;
                        p += 8;
                    }
                    if comp_size == 0xFFFF_FFFF && p + 8 <= data_p + hdr_sz {
                        comp_size = read_u64_le(bytes, p)?;
                        p += 8;
                    }
                    if local_off == 0xFFFF_FFFF && p + 8 <= data_p + hdr_sz {
                        local_off = read_u64_le(bytes, p)?;
                    }
                    break;
                }
                ex = data_p + hdr_sz;
            }
        }
        cursor = next_cursor;

        // Skip directory entries & macOS resource forks (`__MACOSX/`).
        if raw_name.ends_with('/') {
            continue;
        }
        let clean = sanitize_archive_path(raw_name)?;
        if clean.is_empty() || clean.starts_with("__MACOSX/") || clean.ends_with("/.DS_Store") {
            continue;
        }

        ensure!(
            uncomp_size <= limits.max_single_entry_bytes,
            "archive_bomb_detected: entry `{clean}` exceeds single-file limit"
        );
        if uncomp_size > 1024 * 1024
            && uncomp_size
                > comp_size
                    .max(1)
                    .saturating_mul(limits.max_compression_ratio)
        {
            bail!(
                "archive_bomb_detected: suspicious compression ratio on `{clean}` ({uncomp_size}/{comp_size})"
            );
        }

        let local_off = usize::try_from(local_off).context("zip local header offset overflow")?;
        let comp_len = usize::try_from(comp_size).context("zip compressed length overflow")?;
        ensure!(
            local_off.checked_add(30).is_some_and(|e| e <= bytes.len()),
            "truncated zip local header"
        );
        ensure!(
            read_u32_le(bytes, local_off)? == 0x0403_4b50,
            "invalid zip local file header signature"
        );
        let l_name_len = read_u16_le(bytes, local_off + 26)? as usize;
        let l_extra_len = read_u16_le(bytes, local_off + 28)? as usize;
        let data_start = local_off
            .checked_add(30)
            .and_then(|v| v.checked_add(l_name_len))
            .and_then(|v| v.checked_add(l_extra_len))
            .context("zip entry header overflow")?;
        let data_end = data_start
            .checked_add(comp_len)
            .context("zip entry offset overflow")?;
        ensure!(
            data_end <= bytes.len(),
            "truncated zip entry data for `{clean}`"
        );

        // Reject overlapping local header / payload intervals (blocks zbsm overlapping ZIP bombs).
        if let Some((_, &prev_end)) = used_ranges.range(..=local_off).next_back()
            && prev_end > local_off
        {
            bail!("archive_bomb_detected: overlapping zip entry offsets on `{clean}`");
        }
        if let Some((&next_start, _)) = used_ranges.range(local_off..).next()
            && data_end > next_start
        {
            bail!("archive_bomb_detected: overlapping zip entry offsets on `{clean}`");
        }
        used_ranges.insert(local_off, data_end);

        let comp_slice = &bytes[data_start..data_end];

        let mut payload = Vec::new();
        match method {
            0 => {
                ensure!(
                    comp_slice.len() as u64 <= limits.max_single_entry_bytes,
                    "archive_bomb_detected: stored entry too large"
                );
                let next_total = total_uncompressed.saturating_add(comp_slice.len() as u64);
                ensure!(
                    next_total <= limits.max_total_uncompressed_bytes,
                    "archive_bomb_detected: total uncompressed bytes exceeded limit"
                );
                limits.reserve_bytes(comp_slice.len() as u64, &mut mem_guards)?;
                payload.extend_from_slice(comp_slice);
                total_uncompressed = next_total;
            }
            8 => {
                let mut dec = DeflateDecoder::new(comp_slice);
                let mut chunk = [0u8; 64 * 1024];
                loop {
                    let n = dec
                        .read(&mut chunk)
                        .with_context(|| format!("failed to deflate zip entry `{clean}`"))?;
                    if n == 0 {
                        break;
                    }
                    let next_entry = (payload.len() as u64).saturating_add(n as u64);
                    ensure!(
                        next_entry <= limits.max_single_entry_bytes,
                        "archive_bomb_detected: decompressed entry `{clean}` exceeded limit"
                    );
                    total_uncompressed = total_uncompressed.saturating_add(n as u64);
                    ensure!(
                        total_uncompressed <= limits.max_total_uncompressed_bytes,
                        "archive_bomb_detected: total uncompressed bytes exceeded limit"
                    );
                    if next_entry > 1024 * 1024
                        && next_entry
                            > comp_size
                                .max(1)
                                .saturating_mul(limits.max_compression_ratio)
                    {
                        bail!("archive_bomb_detected: inflated ratio exceeded limit on `{clean}`");
                    }
                    if total_uncompressed > 1024 * 1024
                        && total_uncompressed
                            > (bytes.len() as u64)
                                .max(1)
                                .saturating_mul(limits.max_compression_ratio)
                    {
                        bail!("archive_bomb_detected: suspicious overall zip compression ratio");
                    }
                    limits.reserve_bytes(n as u64, &mut mem_guards)?;
                    payload.extend_from_slice(&chunk[..n]);
                }
            }
            other => bail!("unsupported zip compression method `{other}` on `{clean}`"),
        }

        if expected_crc != 0 {
            let actual_crc = crc32fast::hash(&payload);
            ensure!(
                actual_crc == expected_crc,
                "zip CRC32 mismatch on `{clean}` (expected {expected_crc:#x}, got {actual_crc:#x})"
            );
        }

        ensure!(
            total_uncompressed <= limits.max_total_uncompressed_bytes,
            "archive_bomb_detected: total uncompressed bytes exceeded limit"
        );
        if total_uncompressed > 1024 * 1024
            && total_uncompressed
                > (bytes.len() as u64)
                    .max(1)
                    .saturating_mul(limits.max_compression_ratio)
        {
            bail!("archive_bomb_detected: suspicious overall zip compression ratio");
        }
        out.insert(clean, Arc::from(payload));
    }

    Ok((out, mem_guards))
}

/// Safe pure-Rust streaming `.tar.gz` reader supporting POSIX USTAR, GNU LongName (`L`),
/// and PAX extended `path=` headers (required for real Zulip & OarChat `.tar.gz` exports).
/// Streams directly from `GzDecoder` without allocating a full uncompressed tar buffer,
/// and enforces path traversal, total size, and archive-wide compression ratio limits.
pub fn read_targz_safe(bytes: &[u8]) -> Result<BTreeMap<String, Arc<[u8]>>> {
    Ok(read_targz_safe_with_limits(bytes, &ArchiveReadLimits::default())?.0)
}

pub fn read_targz_safe_with_limits(
    bytes: &[u8],
    limits: &ArchiveReadLimits,
) -> Result<ExtractedArchiveEntries> {
    let mut mem_guards = Vec::new();
    let mut gz = GzDecoder::new(bytes);
    let mut out: BTreeMap<String, Arc<[u8]>> = BTreeMap::new();
    let mut next_long_name: Option<String> = None;
    let mut total_tar_bytes: u64 = 0;
    let compressed_floor = (bytes.len() as u64).max(1);
    let max_total = limits.max_total_uncompressed_bytes;
    let max_ratio = limits.max_compression_ratio;

    let check_budget = |total: u64| -> Result<()> {
        ensure!(
            total <= max_total,
            "archive_bomb_detected: decompressed tar.gz exceeded uncompressed byte limit"
        );
        if total > 1024 * 1024 && total > compressed_floor.saturating_mul(max_ratio) {
            bail!("archive_bomb_detected: suspicious tar.gz compression ratio");
        }
        Ok(())
    };

    fn read_cstr(slice: &[u8]) -> Result<&str> {
        let end = slice.iter().position(|&b| b == 0).unwrap_or(slice.len());
        std::str::from_utf8(&slice[..end]).context("non-UTF8 tar header field")
    }

    fn read_exact_bounded(
        r: &mut impl Read,
        buf: &mut [u8],
        total: &mut u64,
        check: &dyn Fn(u64) -> Result<()>,
    ) -> Result<usize> {
        let mut got = 0usize;
        while got < buf.len() {
            let n = r
                .read(&mut buf[got..])
                .context("failed to decompress gzip stream")?;
            if n == 0 {
                break;
            }
            got += n;
            *total = total.saturating_add(n as u64);
            check(*total)?;
        }
        Ok(got)
    }

    fn skip_exact_bounded(
        r: &mut impl Read,
        mut remaining: usize,
        total: &mut u64,
        check: &dyn Fn(u64) -> Result<()>,
    ) -> Result<()> {
        let mut scratch = [0u8; 8192];
        while remaining > 0 {
            let want = remaining.min(scratch.len());
            let n = r
                .read(&mut scratch[..want])
                .context("failed to decompress gzip stream")?;
            ensure!(n > 0, "truncated tar entry payload");
            remaining -= n;
            *total = total.saturating_add(n as u64);
            check(*total)?;
        }
        Ok(())
    }

    loop {
        let mut hdr = [0u8; 512];
        let got = read_exact_bounded(&mut gz, &mut hdr, &mut total_tar_bytes, &check_budget)?;
        if got == 0 {
            break;
        }
        ensure!(got == 512, "truncated tar header block");
        if hdr.iter().all(|&b| b == 0) {
            break;
        }

        let name_part = read_cstr(&hdr[0..100])?;
        let prefix_part = read_cstr(&hdr[345..500])?;
        let size_str = read_cstr(&hdr[124..136])?.trim();
        let size = if size_str.is_empty() {
            0usize
        } else {
            usize::from_str_radix(size_str, 8).context("invalid tar entry octal size")?
        };
        ensure!(
            size as u64 <= limits.max_single_entry_bytes,
            "archive_bomb_detected: tar entry exceeds single-file limit"
        );
        let typeflag = hdr[156];
        let pad = (512 - (size % 512)) % 512;

        match typeflag {
            b'L' | b'x' => {
                ensure!(
                    size <= 64 * 1024,
                    "archive_bomb_detected: tar metadata header too large"
                );
                let mut payload = vec![0u8; size];
                let n =
                    read_exact_bounded(&mut gz, &mut payload, &mut total_tar_bytes, &check_budget)?;
                ensure!(n == size, "truncated tar entry payload");
                skip_exact_bounded(&mut gz, pad, &mut total_tar_bytes, &check_budget)?;
                if typeflag == b'L' {
                    next_long_name = Some(read_cstr(&payload)?.to_string());
                } else if let Ok(pax_txt) = std::str::from_utf8(&payload) {
                    for line in pax_txt.lines() {
                        if let Some((_, rest)) = line.split_once(' ')
                            && let Some(p) = rest.strip_prefix("path=")
                        {
                            next_long_name = Some(p.to_string());
                        }
                    }
                }
            }
            0 | b'0' => {
                let raw_name = if let Some(long) = next_long_name.take() {
                    long
                } else if prefix_part.is_empty() {
                    name_part.to_string()
                } else {
                    format!("{prefix_part}/{name_part}")
                };
                if raw_name.ends_with('/') {
                    skip_exact_bounded(&mut gz, size + pad, &mut total_tar_bytes, &check_budget)?;
                    continue;
                }
                let clean = sanitize_archive_path(&raw_name)?;
                if clean.is_empty() || clean.starts_with("__MACOSX/") {
                    skip_exact_bounded(&mut gz, size + pad, &mut total_tar_bytes, &check_budget)?;
                    continue;
                }
                ensure!(
                    out.len() < MAX_ARCHIVE_ENTRIES,
                    "tar archive exceeds max entry limit"
                );
                limits.reserve_bytes(size as u64, &mut mem_guards)?;
                let mut payload = vec![0u8; size];
                let n =
                    read_exact_bounded(&mut gz, &mut payload, &mut total_tar_bytes, &check_budget)?;
                ensure!(n == size, "truncated tar entry payload");
                skip_exact_bounded(&mut gz, pad, &mut total_tar_bytes, &check_budget)?;
                out.insert(clean, Arc::from(payload));
            }
            _ => {
                next_long_name = None;
                skip_exact_bounded(&mut gz, size + pad, &mut total_tar_bytes, &check_budget)?;
            }
        }
    }

    Ok((out, mem_guards))
}

// ============================================================================
// Common Helpers (Root Strip, Timestamps, Slack mrkdwn & Emoji, CSV)
// ============================================================================

/// Strips a single common top-level wrapper folder when archives are zipped as `export_dir/...`.
fn strip_common_top_dir<V>(entries: BTreeMap<String, V>) -> BTreeMap<String, V> {
    if entries.is_empty() {
        return entries;
    }
    let mut first_segs: HashSet<&str> = HashSet::new();
    for k in entries.keys() {
        match k.split_once('/') {
            Some((head, _)) => {
                first_segs.insert(head);
            }
            None => return entries,
        }
    }
    if first_segs.len() != 1 {
        return entries;
    }
    let prefix = format!("{}/", first_segs.into_iter().next().unwrap());
    entries
        .into_iter()
        .filter_map(|(k, v)| k.strip_prefix(&prefix).map(|rest| (rest.to_string(), v)))
        .collect()
}

fn parse_slack_ts(ts: &str) -> DateTime<Utc> {
    let secs = ts
        .split('.')
        .next()
        .and_then(|s| s.parse::<i64>().ok())
        .unwrap_or(0);
    let micros = ts
        .split('.')
        .nth(1)
        .and_then(|s| s.parse::<u32>().ok())
        .unwrap_or(0);
    Utc.timestamp_opt(secs, (micros % 1_000_000) * 1000)
        .single()
        .unwrap_or_else(Utc::now)
}

fn parse_epoch_ms(ms: i64) -> DateTime<Utc> {
    Utc.timestamp_millis_opt(ms)
        .single()
        .unwrap_or_else(Utc::now)
}

fn parse_epoch_secs(secs: i64) -> DateTime<Utc> {
    Utc.timestamp_opt(secs, 0).single().unwrap_or_else(Utc::now)
}

fn parse_iso_or_epoch(s: &str) -> DateTime<Utc> {
    let t = s.trim();
    if let Ok(dt) = DateTime::parse_from_rfc3339(t) {
        return dt.with_timezone(&Utc);
    }
    if let Ok(n) = t.parse::<i64>() {
        return if n > 10_000_000_000 {
            parse_epoch_ms(n)
        } else {
            parse_epoch_secs(n)
        };
    }
    Utc::now()
}

fn normalize_channel_slug(raw: &str, fallback: &str) -> String {
    let mut s = String::new();
    for ch in raw.trim().chars() {
        if ch.is_alphanumeric() || matches!(ch, '-' | '_') {
            for lc in ch.to_lowercase() {
                s.push(lc);
            }
        } else if ch.is_whitespace() || ch == '.' || ch == '/' {
            s.push('-');
        }
    }
    let trimmed = s.trim_matches('-');
    if trimmed.is_empty() {
        fallback.to_string()
    } else {
        trimmed.chars().take(60).collect()
    }
}

fn guess_mime(filename: &str) -> String {
    let ext = filename
        .rsplit('.')
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    match ext.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "svg" => "image/svg+xml",
        "pdf" => "application/pdf",
        "txt" | "md" | "log" => "text/plain",
        "json" | "jsonl" => "application/json",
        "csv" => "text/csv",
        "zip" => "application/zip",
        "mp4" => "video/mp4",
        "mp3" => "audio/mpeg",
        _ => "application/octet-stream",
    }
    .to_string()
}

pub fn slack_emoji_to_unicode(shortcode: &str) -> String {
    let raw_clean = shortcode
        .trim_matches(':')
        .split("::")
        .next()
        .unwrap_or("")
        .trim();
    let clean = truncate_utf8_bytes(raw_clean, MAX_EMOJI_SHORTCODE_BYTES);
    if clean.is_empty() {
        return String::new();
    }
    match clean {
        "+1" | "thumbsup" => "👍".into(),
        "-1" | "thumbsdown" => "👎".into(),
        "heart" | "red_heart" => "❤️".into(),
        "tada" => "🎉".into(),
        "rocket" => "🚀".into(),
        "eyes" => "👀".into(),
        "fire" => "🔥".into(),
        "white_check_mark" | "check" => "✅".into(),
        "100" => "💯".into(),
        "clap" => "👏".into(),
        "smile" | "grinning" => "😄".into(),
        "joy" | "laughing" => "😂".into(),
        "thinking_face" => "🤔".into(),
        "wave" => "👋".into(),
        "pray" => "🙏".into(),
        "sparkles" => "✨".into(),
        "warning" => "⚠️".into(),
        "star" => "⭐".into(),
        other if !other.is_ascii() => other.to_string(),
        other => format!(":{other}:"),
    }
}

fn push_str_bounded(
    out: &mut String,
    s: &str,
    max_out_bytes: usize,
    global_budget_rem: Option<u64>,
) -> Result<()> {
    let next = out.len().saturating_add(s.len());
    if next > max_out_bytes {
        bail!(
            "import_archive_too_large_for_online: expanded Slack message exceeded output byte limit ({max_out_bytes} bytes)"
        );
    }
    if let Some(rem) = global_budget_rem
        && (next as u64) > rem
    {
        bail!(
            "import_memory_budget_exceeded: expanded Slack message exceeded process memory budget"
        );
    }
    out.push_str(s);
    Ok(())
}

/// Single-pass O(n) HTML entity decoder (`&lt;`, `&gt;`, `&amp;` without double-unescaping
/// `&amp;lt;`) that checks `max_out_bytes` and `global_budget_rem` BEFORE every push.
fn push_unescaped_bounded(
    out: &mut String,
    s: &str,
    max_out_bytes: usize,
    global_budget_rem: Option<u64>,
) -> Result<()> {
    let bytes = s.as_bytes();
    let mut i = 0usize;
    let mut lit_start = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'&' {
            let rest = &s[i..];
            let replacement = if rest.starts_with("&lt;") {
                Some(("<", 4usize))
            } else if rest.starts_with("&gt;") {
                Some((">", 4usize))
            } else if rest.starts_with("&amp;") {
                Some(("&", 5usize))
            } else {
                None
            };
            if let Some((rep, skip)) = replacement {
                if i > lit_start {
                    push_str_bounded(out, &s[lit_start..i], max_out_bytes, global_budget_rem)?;
                }
                push_str_bounded(out, rep, max_out_bytes, global_budget_rem)?;
                i += skip;
                lit_start = i;
                continue;
            }
        }
        i += 1;
    }
    if lit_start < bytes.len() {
        push_str_bounded(out, &s[lit_start..], max_out_bytes, global_budget_rem)?;
    }
    Ok(())
}

/// Converts Slack `mrkdwn` tokens (`<@U123>`, `<#C123|name>`, `<!here>`, `<url|label>`,
/// HTML entities) into standard OarChat Markdown + mention user list in a single O(n) pass
/// with bounded mention/channel display names, `HashSet` deduplication, bounded token count,
/// and strict output byte cap checked before every append (F-8de1c0e44a, F-a6f8002f38).
fn convert_slack_mrkdwn_bounded(
    raw: &str,
    user_names: &HashMap<String, String>,
    channel_names: &HashMap<String, String>,
    max_out_bytes: usize,
    global_budget_rem: Option<u64>,
) -> Result<(String, Vec<String>, bool)> {
    let init_cap = raw
        .len()
        .min(max_out_bytes)
        .min(global_budget_rem.unwrap_or(u64::MAX) as usize)
        .min(4096);
    let mut out = String::with_capacity(init_cap);
    let mut mentioned_users: Vec<String> = Vec::new();
    let mut seen_mentions: HashSet<&str> = HashSet::new();
    let mut mention_all = false;
    let bytes = raw.as_bytes();
    let mut i = 0usize;
    let mut lit_start = 0usize;
    // Monotonic `>` cursor ensures every byte of `raw` is scanned at most once (O(n)).
    let mut next_gt: Option<usize> = bytes.iter().position(|&b| b == b'>');
    let mut token_count = 0usize;

    while i < bytes.len() {
        if token_count >= MAX_SLACK_MRKDWN_TOKENS {
            break;
        }
        if bytes[i] == b'<' {
            while let Some(gt) = next_gt {
                if gt > i {
                    break;
                }
                next_gt = bytes[i + 1..]
                    .iter()
                    .position(|&b| b == b'>')
                    .map(|rel| i + 1 + rel);
            }
            if let Some(gt) = next_gt {
                if i > lit_start {
                    push_unescaped_bounded(
                        &mut out,
                        &raw[lit_start..i],
                        max_out_bytes,
                        global_budget_rem,
                    )?;
                }
                token_count += 1;
                let token = &raw[i + 1..gt];
                if let Some(rest) = token.strip_prefix('@') {
                    let (uid, explicit_name) = rest
                        .split_once('|')
                        .map(|(a, b)| (a, Some(b)))
                        .unwrap_or((rest, None));
                    let display_raw: &str = explicit_name
                        .filter(|s| !s.is_empty())
                        .or_else(|| user_names.get(uid).map(String::as_str))
                        .unwrap_or(uid);
                    let display = truncate_utf8_bytes(display_raw, MAX_SLACK_MENTION_NAME_BYTES);
                    if !uid.is_empty()
                        && mentioned_users.len() < MAX_SLACK_MRKDWN_TOKENS
                        && seen_mentions.insert(uid)
                    {
                        mentioned_users.push(
                            truncate_utf8_bytes(uid, MAX_SLACK_MENTION_NAME_BYTES).to_string(),
                        );
                    }
                    push_str_bounded(&mut out, "@", max_out_bytes, global_budget_rem)?;
                    push_unescaped_bounded(&mut out, display, max_out_bytes, global_budget_rem)?;
                } else if let Some(rest) = token.strip_prefix('#') {
                    let (cid, cname) = rest
                        .split_once('|')
                        .map(|(a, b)| (a, Some(b)))
                        .unwrap_or((rest, None));
                    let display_raw: &str = cname
                        .filter(|s| !s.is_empty())
                        .or_else(|| channel_names.get(cid).map(String::as_str))
                        .unwrap_or(cid);
                    let display = truncate_utf8_bytes(display_raw, MAX_SLACK_MENTION_NAME_BYTES);
                    push_str_bounded(&mut out, "#", max_out_bytes, global_budget_rem)?;
                    push_unescaped_bounded(&mut out, display, max_out_bytes, global_budget_rem)?;
                } else if let Some(rest) = token.strip_prefix('!') {
                    let cmd = rest.split('|').next().unwrap_or(rest);
                    if matches!(cmd, "here" | "channel" | "everyone") {
                        mention_all = true;
                        push_str_bounded(&mut out, "@all", max_out_bytes, global_budget_rem)?;
                    } else {
                        push_str_bounded(&mut out, "@", max_out_bytes, global_budget_rem)?;
                        push_unescaped_bounded(
                            &mut out,
                            truncate_utf8_bytes(cmd, MAX_SLACK_MENTION_NAME_BYTES),
                            max_out_bytes,
                            global_budget_rem,
                        )?;
                    }
                } else if let Some((url, label)) = token.split_once('|') {
                    if url.starts_with("http://") || url.starts_with("https://") {
                        push_str_bounded(&mut out, "[", max_out_bytes, global_budget_rem)?;
                        push_unescaped_bounded(&mut out, label, max_out_bytes, global_budget_rem)?;
                        push_str_bounded(&mut out, "](", max_out_bytes, global_budget_rem)?;
                        push_unescaped_bounded(&mut out, url, max_out_bytes, global_budget_rem)?;
                        push_str_bounded(&mut out, ")", max_out_bytes, global_budget_rem)?;
                    } else if let Some(email) = url.strip_prefix("mailto:") {
                        push_unescaped_bounded(&mut out, email, max_out_bytes, global_budget_rem)?;
                    } else {
                        push_unescaped_bounded(&mut out, label, max_out_bytes, global_budget_rem)?;
                    }
                } else {
                    push_unescaped_bounded(&mut out, token, max_out_bytes, global_budget_rem)?;
                }
                i = gt + 1;
                lit_start = i;
                continue;
            } else {
                break;
            }
        }
        i += 1;
    }
    if lit_start < bytes.len() {
        push_unescaped_bounded(
            &mut out,
            &raw[lit_start..],
            max_out_bytes,
            global_budget_rem,
        )?;
    }
    Ok((out, mentioned_users, mention_all))
}

/// Converts Slack `mrkdwn` tokens (`<@U123>`, `<#C123|name>`, `<!here>`, `<url|label>`,
/// HTML entities) into standard OarChat Markdown + mention user list.
pub fn convert_slack_mrkdwn(
    raw: &str,
    user_names: &HashMap<String, String>,
    channel_names: &HashMap<String, String>,
) -> (String, Vec<String>, bool) {
    let cap = raw
        .len()
        .saturating_mul(4)
        .clamp(64 * 1024, MAX_SLACK_MRKDWN_OUTPUT_BYTES);
    convert_slack_mrkdwn_bounded(raw, user_names, channel_names, cap, None)
        .unwrap_or_else(|_| (truncate_utf8_bytes(raw, cap).to_string(), Vec::new(), false))
}

fn parse_csv_rows_budgeted(
    input: &str,
    limits: &ArchiveReadLimits,
) -> Result<(Vec<Vec<String>>, MemoryAccountant)> {
    ensure!(
        input.len() as u64 <= limits.max_single_entry_bytes,
        "archive_bomb_detected: CSV entry ({} bytes) exceeds single-entry limit ({} bytes)",
        input.len(),
        limits.max_single_entry_bytes
    );
    let mut acc = limits.new_temp_accountant();
    let input = input.strip_prefix('\u{FEFF}').unwrap_or(input);
    let mut rows = Vec::new();
    let mut row = Vec::new();
    let mut field = String::new();
    let mut in_quotes = false;
    let mut chars = input.chars().peekable();
    while let Some(c) = chars.next() {
        if in_quotes {
            if c == '"' {
                if chars.peek() == Some(&'"') {
                    chars.next();
                    field.push('"');
                } else {
                    in_quotes = false;
                }
            } else {
                field.push(c);
            }
        } else {
            match c {
                '"' if field.is_empty() => in_quotes = true,
                ',' => {
                    acc.charge(48u64.saturating_add(field.capacity() as u64))?;
                    row.push(std::mem::take(&mut field));
                }
                '\r' => {
                    if chars.peek() == Some(&'\n') {
                        chars.next();
                    }
                    acc.charge(48u64.saturating_add(field.capacity() as u64))?;
                    row.push(std::mem::take(&mut field));
                    if !row.iter().all(|s| s.trim().is_empty()) {
                        acc.charge(48)?;
                        rows.push(std::mem::take(&mut row));
                    } else {
                        row.clear();
                    }
                }
                '\n' => {
                    acc.charge(48u64.saturating_add(field.capacity() as u64))?;
                    row.push(std::mem::take(&mut field));
                    if !row.iter().all(|s| s.trim().is_empty()) {
                        acc.charge(48)?;
                        rows.push(std::mem::take(&mut row));
                    } else {
                        row.clear();
                    }
                }
                other => field.push(other),
            }
        }
    }
    if !field.is_empty() || !row.is_empty() {
        acc.charge(48u64.saturating_add(field.capacity() as u64))?;
        row.push(field);
        if !row.iter().all(|s| s.trim().is_empty()) {
            acc.charge(48)?;
            rows.push(row);
        }
    }
    acc.flush()?;
    Ok((rows, acc))
}

fn strip_nul_in_place(s: &mut String) {
    if s.contains('\0') {
        s.retain(|c| c != '\0');
    }
}

fn strip_nul_in_json(v: &mut Value) {
    match v {
        Value::String(s) => strip_nul_in_place(s),
        Value::Array(arr) => {
            for item in arr {
                strip_nul_in_json(item);
            }
        }
        Value::Object(map) => {
            for val in map.values_mut() {
                strip_nul_in_json(val);
            }
        }
        _ => {}
    }
}

fn sanitize_archive_nul_bytes(archive: &mut NormalizedArchive) {
    strip_nul_in_place(&mut archive.source_instance_id);
    for w in &mut archive.warnings {
        strip_nul_in_place(w);
    }
    for t in &mut archive.teams {
        strip_nul_in_place(&mut t.name);
        strip_nul_in_place(&mut t.display_name);
    }
    for u in &mut archive.users {
        strip_nul_in_place(&mut u.source_id);
        strip_nul_in_place(&mut u.username);
        strip_nul_in_place(&mut u.display_name);
        if let Some(ref mut e) = u.email {
            strip_nul_in_place(e);
        }
        if let Some(ref mut t) = u.title {
            strip_nul_in_place(t);
        }
        strip_nul_in_place(&mut u.role);
    }
    for c in &mut archive.categories {
        strip_nul_in_place(&mut c.source_id);
        strip_nul_in_place(&mut c.name);
    }
    for ch in &mut archive.channels {
        strip_nul_in_place(&mut ch.source_id);
        if let Some(ref mut t) = ch.team_name {
            strip_nul_in_place(t);
        }
        strip_nul_in_place(&mut ch.name);
        strip_nul_in_place(&mut ch.topic);
        strip_nul_in_place(&mut ch.kind);
        if let Some(ref mut c) = ch.category_name {
            strip_nul_in_place(c);
        }
        if let Some(ref mut cr) = ch.creator_source_id {
            strip_nul_in_place(cr);
        }
        for m in &mut ch.member_source_ids {
            strip_nul_in_place(m);
        }
        if let Some(ref mut dk) = ch.dm_key {
            strip_nul_in_place(dk);
        }
    }
    for msg in &mut archive.messages {
        strip_nul_in_place(&mut msg.source_id);
        strip_nul_in_place(&mut msg.channel_source_id);
        if let Some(ref mut p) = msg.parent_source_id {
            strip_nul_in_place(p);
        }
        strip_nul_in_place(&mut msg.sender_source_id);
        strip_nul_in_place(&mut msg.text);
        for u in &mut msg.mention_source_user_ids {
            strip_nul_in_place(u);
        }
        for att in &mut msg.attachments {
            strip_nul_in_place(&mut att.file_source_id);
            strip_nul_in_place(&mut att.name);
        }
        for rx in &mut msg.reactions {
            strip_nul_in_place(&mut rx.user_source_id);
            strip_nul_in_place(&mut rx.emoji);
        }
        if let Some(ref mut pb) = msg.pinned_by_source_id {
            strip_nul_in_place(pb);
        }
        if let Some(ref mut extra) = msg.extra_body {
            for val in extra.values_mut() {
                strip_nul_in_json(val);
            }
        }
    }
    for f in &mut archive.files {
        strip_nul_in_place(&mut f.source_id);
        if let Some(ref mut u) = f.uploader_source_id {
            strip_nul_in_place(u);
        }
        strip_nul_in_place(&mut f.name);
        strip_nul_in_place(&mut f.mime);
        if let Some(ref mut u) = f.remote_url {
            strip_nul_in_place(u);
        }
    }
}

// ============================================================================
// Unified Dispatch Entrypoint
// ============================================================================

pub fn parse_source_archive(
    source: &str,
    raw_bytes: &[u8],
    opts: &ParseOptions,
) -> Result<NormalizedArchive> {
    let mut archive = match source.trim().to_ascii_lowercase().as_str() {
        "slack" => parse_slack_zip_with_limits(raw_bytes, &opts.limits)?,
        "mattermost" => {
            parse_mattermost_zip_with_limits(raw_bytes, opts.team_filter.as_deref(), &opts.limits)?
        }
        "zulip" => parse_zulip_targz_with_limits(
            raw_bytes,
            opts.zulip_topic_mode.as_deref().unwrap_or("thread"),
            &opts.limits,
        )?,
        "rocketchat" => parse_rocketchat_zip_with_limits(raw_bytes, &opts.limits)?,
        "discord" => parse_discord_archive_with_limits(raw_bytes, &opts.limits)?,
        "oarchat" => parse_oarchat_archive_with_limits(
            raw_bytes,
            opts.passphrase.as_deref(),
            opts.allow_encrypted_preview_without_passphrase,
            &opts.limits,
        )?,
        other => bail!("unsupported import source `{other}`"),
    };
    sanitize_archive_nul_bytes(&mut archive);
    Ok(archive)
}

// ============================================================================
// 1. Slack Workspace Export ZIP Parser
// ============================================================================

pub fn parse_slack_zip(bytes: &[u8]) -> Result<NormalizedArchive> {
    parse_slack_zip_with_limits(bytes, &ArchiveReadLimits::default())
}

pub fn parse_slack_zip_with_limits(
    bytes: &[u8],
    limits: &ArchiveReadLimits,
) -> Result<NormalizedArchive> {
    let (raw_entries, mem_guards) = read_zip_safe_with_limits(bytes, limits)?;
    let entries = strip_common_top_dir(raw_entries);
    let mut archive = NormalizedArchive {
        source: "slack".into(),
        ..Default::default()
    };
    let mut retained_acc = limits.new_retained_accountant();

    let mut user_names: HashMap<String, String> = HashMap::new();
    let mut slack_team_id: Option<String> = None;
    if let Some(ub) = entries.get("users.json") {
        let (arr, _dom_acc) = limits.parse_json_array_budgeted(ub, "Slack users.json")?;
        for u in arr {
            if slack_team_id.is_none() {
                slack_team_id = u
                    .get("team_id")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string);
            }
            let Some(id) = u.get("id").and_then(Value::as_str) else {
                continue;
            };
            let username = u
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or(id)
                .to_string();
            let prof = u.get("profile");
            let display = prof
                .and_then(|p| p.get("display_name"))
                .and_then(Value::as_str)
                .filter(|s| !s.trim().is_empty())
                .or_else(|| {
                    u.get("real_name")
                        .and_then(Value::as_str)
                        .filter(|s| !s.trim().is_empty())
                })
                .unwrap_or(&username)
                .to_string();
            let email = prof
                .and_then(|p| p.get("email"))
                .and_then(Value::as_str)
                .filter(|s| !s.trim().is_empty())
                .map(str::to_string);
            let title = prof
                .and_then(|p| p.get("title"))
                .and_then(Value::as_str)
                .filter(|s| !s.trim().is_empty())
                .map(str::to_string);
            let is_owner = u.get("is_owner").and_then(Value::as_bool).unwrap_or(false);
            let is_admin = u.get("is_admin").and_then(Value::as_bool).unwrap_or(false);
            let deleted = u.get("deleted").and_then(Value::as_bool).unwrap_or(false);
            user_names.insert(
                id.to_string(),
                truncate_utf8_bytes(&display, MAX_SLACK_MENTION_NAME_BYTES).to_string(),
            );
            archive.push_user_budgeted(
                NormalizedUser {
                    source_id: id.to_string(),
                    username,
                    display_name: display,
                    email,
                    title,
                    role: if is_owner {
                        "owner"
                    } else if is_admin {
                        "admin"
                    } else {
                        "member"
                    }
                    .into(),
                    deactivated: deleted,
                    is_member: !deleted,
                },
                limits,
                &mut retained_acc,
            )?;
        }
    }

    let mut channel_dir_to_id: HashMap<String, String> = HashMap::new();
    let mut channel_names: HashMap<String, String> = HashMap::new();

    for (meta_file, kind) in [
        ("channels.json", "public"),
        ("groups.json", "private"),
        ("dms.json", "direct"),
        ("mpims.json", "direct"),
    ] {
        let Some(cb) = entries.get(meta_file) else {
            continue;
        };
        let (arr, _dom_acc) =
            limits.parse_json_array_budgeted(cb, &format!("Slack `{meta_file}`"))?;
        for c in arr {
            let Some(id) = c.get("id").and_then(Value::as_str) else {
                continue;
            };
            let members: Vec<String> = c
                .get("members")
                .and_then(Value::as_array)
                .map(|xs| {
                    xs.iter()
                        .filter_map(Value::as_str)
                        .map(str::to_string)
                        .collect()
                })
                .unwrap_or_default();
            let raw_name = c
                .get("name")
                .and_then(Value::as_str)
                .filter(|s| !s.trim().is_empty())
                .map(str::to_string)
                .unwrap_or_else(|| {
                    if kind == "direct" && !members.is_empty() {
                        format!("dm-{}", members.join("-").to_ascii_lowercase())
                    } else {
                        id.to_ascii_lowercase()
                    }
                });
            let dir_key = if kind == "direct" && c.get("name").is_none() {
                id.to_string()
            } else {
                raw_name.clone()
            };
            let topic = c
                .get("topic")
                .and_then(|t| t.get("value"))
                .and_then(Value::as_str)
                .or_else(|| {
                    c.get("purpose")
                        .and_then(|t| t.get("value"))
                        .and_then(Value::as_str)
                })
                .unwrap_or("")
                .to_string();
            let archived = c
                .get("is_archived")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let creator = c.get("creator").and_then(Value::as_str).map(str::to_string);
            let created_at = c
                .get("created")
                .and_then(Value::as_i64)
                .map(parse_epoch_secs)
                .unwrap_or_else(Utc::now);
            let dm_key = if kind == "direct" && !members.is_empty() {
                let mut sorted = members.clone();
                sorted.sort();
                Some(format!("slack:{}", sorted.join(":")))
            } else {
                None
            };
            channel_dir_to_id.insert(id.to_string(), id.to_string());
            channel_dir_to_id.insert(dir_key, id.to_string());
            channel_dir_to_id.insert(raw_name.clone(), id.to_string());
            channel_names.insert(
                id.to_string(),
                truncate_utf8_bytes(&raw_name, MAX_SLACK_MENTION_NAME_BYTES).to_string(),
            );
            archive.push_channel_budgeted(
                NormalizedChannel {
                    source_id: id.to_string(),
                    team_name: None,
                    name: normalize_channel_slug(&raw_name, &id.to_ascii_lowercase()),
                    topic,
                    kind: kind.into(),
                    visibility_verified: true,
                    category_name: None,
                    archived,
                    creator_source_id: creator,
                    member_source_ids: members,
                    dm_key,
                    created_at,
                },
                limits,
                &mut retained_acc,
            )?;
        }
    }

    ensure!(
        !archive.channels.is_empty(),
        "Slack export archive missing channels.json / groups.json / dms.json"
    );

    let mut seen_files: HashSet<String> = HashSet::new();
    for (path, data) in &entries {
        if !path.ends_with(".json") || !path.contains('/') {
            continue;
        }
        let Some((dir, file)) = path.split_once('/') else {
            continue;
        };
        if file.contains('/') {
            continue;
        }
        let Some(ch_id) = channel_dir_to_id.get(dir).cloned() else {
            continue;
        };
        let (msgs, _dom_acc) = match limits.parse_json_array_budgeted(data, path) {
            Ok(v) => v,
            Err(err) if is_fatal_parse_limit_err(&err) => return Err(err),
            Err(_) => {
                archive.push_warning_bounded(
                    format!("Skipped unreadable Slack log `{path}`"),
                    &mut retained_acc,
                )?;
                continue;
            }
        };
        for m in msgs {
            if m.get("type").and_then(Value::as_str) != Some("message") {
                continue;
            }
            if matches!(
                m.get("subtype").and_then(Value::as_str),
                Some("channel_join" | "channel_leave" | "channel_purpose" | "channel_topic")
            ) {
                continue;
            }
            let Some(ts) = m.get("ts").and_then(Value::as_str) else {
                continue;
            };
            let sender = m
                .get("user")
                .and_then(Value::as_str)
                .or_else(|| m.get("bot_id").and_then(Value::as_str))
                .unwrap_or("slack_system")
                .to_string();
            let raw_text = m.get("text").and_then(Value::as_str).unwrap_or("");
            let max_msg_out = limits
                .max_retained_bytes
                .saturating_sub(retained_acc.used_local_bytes())
                .min(limits.max_single_entry_bytes)
                .min(MAX_SLACK_MRKDWN_OUTPUT_BYTES as u64) as usize;
            let (text, mentions, mention_all) = convert_slack_mrkdwn_bounded(
                raw_text,
                &user_names,
                &channel_names,
                max_msg_out,
                retained_acc.global_remaining_bytes(),
            )?;
            let thread_ts = m.get("thread_ts").and_then(Value::as_str);
            let parent_source_id = thread_ts
                .filter(|t| *t != ts)
                .map(|t| format!("{ch_id}:{t}"));
            let msg_source_id = format!("{ch_id}:{ts}");
            let created_at = parse_slack_ts(ts);
            let edited_at = m
                .get("edited")
                .and_then(|e| e.get("ts"))
                .and_then(Value::as_str)
                .map(parse_slack_ts);

            let mut att_refs = Vec::new();
            if let Some(files) = m.get("files").and_then(Value::as_array) {
                for f in files {
                    let fid = f
                        .get("id")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string();
                    if fid.is_empty() {
                        continue;
                    }
                    let fname = f
                        .get("name")
                        .and_then(Value::as_str)
                        .or_else(|| f.get("title").and_then(Value::as_str))
                        .unwrap_or(&fid)
                        .to_string();
                    let mime = f
                        .get("mimetype")
                        .and_then(Value::as_str)
                        .map(str::to_string)
                        .unwrap_or_else(|| guess_mime(&fname));
                    let size = f.get("size").and_then(Value::as_i64).unwrap_or(0);
                    let remote_url = f
                        .get("url_private_download")
                        .or_else(|| f.get("url_private"))
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty() && s.len() <= MAX_REMOTE_ATTACHMENT_URL_BYTES)
                        .map(str::to_string);
                    let offline = entries
                        .get(&format!("{dir}/attachments/{fid}-{fname}"))
                        .or_else(|| entries.get(&format!("{dir}/attachments/{fid}_{fname}")))
                        .or_else(|| entries.get(&format!("{dir}/{fid}-{fname}")))
                        .or_else(|| entries.get(&format!("{dir}/{fid}_{fname}")))
                        .or_else(|| entries.get(&format!("__uploads/{fid}/{fname}")))
                        .or_else(|| entries.get(&format!("files/{fid}-{fname}")))
                        .or_else(|| entries.get(&format!("files/{fid}_{fname}")))
                        .or_else(|| entries.get(&format!("{fid}-{fname}")))
                        .or_else(|| entries.get(&format!("{fid}_{fname}")))
                        .cloned();
                    att_refs.push(NormalizedAttachmentRef {
                        file_source_id: fid.clone(),
                        name: fname.clone(),
                    });
                    if seen_files.insert(fid.clone()) {
                        archive.push_file_budgeted(
                            NormalizedFile {
                                source_id: fid,
                                uploader_source_id: Some(sender.clone()),
                                name: fname,
                                mime,
                                size: offline.as_ref().map(|b| b.len() as i64).unwrap_or(size),
                                bytes: offline,
                                remote_url,
                                created_at,
                            },
                            limits,
                            &mut retained_acc,
                        )?;
                    }
                }
            }

            if text.trim().is_empty() && att_refs.is_empty() {
                continue;
            }

            let mut reactions = Vec::new();
            let mut rx_bytes_acc = 0u64;
            if let Some(rx) = m.get("reactions").and_then(Value::as_array) {
                for r in rx {
                    if reactions.len() >= MAX_REACTIONS_PER_MESSAGE {
                        break;
                    }
                    let Some(ename) = r.get("name").and_then(Value::as_str) else {
                        continue;
                    };
                    let emoji = slack_emoji_to_unicode(ename);
                    if emoji.is_empty() {
                        continue;
                    }
                    if let Some(uids) = r.get("users").and_then(Value::as_array) {
                        for u in uids
                            .iter()
                            .filter_map(Value::as_str)
                            .take(MAX_USERS_PER_REACTION)
                        {
                            if !push_reaction_budgeted(
                                &mut reactions,
                                u,
                                &emoji,
                                created_at,
                                &mut rx_bytes_acc,
                                &retained_acc,
                            )? {
                                break;
                            }
                        }
                    }
                }
            }

            let pinned = m
                .get("pinned_to")
                .and_then(Value::as_array)
                .is_some_and(|a| !a.is_empty())
                || m.get("is_pinned").and_then(Value::as_bool).unwrap_or(false);

            archive.push_message_budgeted(
                NormalizedMessage {
                    source_id: msg_source_id,
                    channel_source_id: ch_id.clone(),
                    parent_source_id,
                    sender_source_id: sender,
                    text,
                    mention_source_user_ids: mentions,
                    mention_all,
                    attachments: att_refs,
                    reactions,
                    pinned,
                    pinned_by_source_id: None,
                    extra_body: None,
                    created_at,
                    edited_at,
                },
                limits,
                &mut retained_acc,
            )?;
        }
    }

    if archive.source_instance_id.is_empty() {
        let inst = slack_team_id.unwrap_or_else(|| compute_archive_instance_fingerprint(&archive));
        archive.set_source_instance_id_budgeted(inst, &mut retained_acc)?;
    }

    drop(entries);
    archive.finish_budget(retained_acc, mem_guards)
}

fn compute_archive_instance_fingerprint(archive: &NormalizedArchive) -> String {
    let mut tokens: Vec<String> = Vec::new();
    for t in &archive.teams {
        tokens.push(format!("t:{}", t.name));
    }
    for u in &archive.users {
        tokens.push(format!(
            "u:{}:{}",
            u.source_id,
            u.email.as_deref().unwrap_or(&u.username)
        ));
    }
    for c in &archive.channels {
        tokens.push(format!("c:{}:{}:{}", c.source_id, c.kind, c.name));
    }
    tokens.sort();
    tokens.dedup();
    let mut h = Sha256::new();
    h.update(archive.source.as_bytes());
    h.update(b"|inst|");
    for t in tokens.iter().take(256) {
        h.update(t.as_bytes());
        h.update(b"\n");
    }
    hex::encode(h.finalize())[..20].to_string()
}

// ============================================================================
// 2. Mattermost `mmctl` Bulk Export ZIP Parser (`import.jsonl` + `data/`)
// ============================================================================

#[allow(clippy::too_many_arguments)]
fn add_mm_channel_member(
    ch_members_by_cid: &mut HashMap<String, HashSet<String>>,
    total_memberships: &mut usize,
    team: &str,
    ch: &str,
    user: &str,
    max_member_channels: usize,
    max_members_per_ch: usize,
    max_total_memberships: usize,
    retained_acc: &mut MemoryAccountant,
) -> Result<()> {
    let key_bytes = 96u64
        .saturating_add(team.len() as u64)
        .saturating_add(1)
        .saturating_add(ch.len() as u64);
    retained_acc.ensure_headroom(key_bytes)?;
    let cid_key = format!("{team}/{ch}");
    let cur_ch_count = ch_members_by_cid.len();
    let set = match ch_members_by_cid.entry(cid_key) {
        std::collections::hash_map::Entry::Occupied(e) => e.into_mut(),
        std::collections::hash_map::Entry::Vacant(e) => {
            ensure!(
                cur_ch_count < max_member_channels,
                "import_archive_too_large_for_online: Mattermost channel membership map exceeded online limit"
            );
            retained_acc.charge(key_bytes)?;
            e.insert(HashSet::new())
        }
    };
    if !set.contains(user) {
        ensure!(
            set.len() < max_members_per_ch && *total_memberships < max_total_memberships,
            "import_archive_too_large_for_online: Mattermost channel member count exceeded online limit"
        );
        retained_acc.charge(80u64.saturating_add(user.len() as u64))?;
        set.insert(user.to_string());
        *total_memberships += 1;
    }
    Ok(())
}

pub fn parse_mattermost_zip(bytes: &[u8], team_filter: Option<&str>) -> Result<NormalizedArchive> {
    parse_mattermost_zip_with_limits(bytes, team_filter, &ArchiveReadLimits::default())
}

pub fn parse_mattermost_zip_with_limits(
    bytes: &[u8],
    team_filter: Option<&str>,
    limits: &ArchiveReadLimits,
) -> Result<NormalizedArchive> {
    let (raw_entries, mem_guards) = read_zip_safe_with_limits(bytes, limits)?;
    let entries = strip_common_top_dir(raw_entries);
    let jsonl_bytes = entries
        .get("import.jsonl")
        .or_else(|| {
            entries
                .iter()
                .find(|(k, _)| k.ends_with(".jsonl") && !k.contains('/'))
                .map(|(_, v)| v)
        })
        .context("Mattermost export missing root `import.jsonl`")?;
    let jsonl = std::str::from_utf8(jsonl_bytes).context("Mattermost import.jsonl is not UTF-8")?;

    let mut archive = NormalizedArchive {
        source: "mattermost".into(),
        ..Default::default()
    };
    let mut retained_acc = limits.new_retained_accountant();
    let mut seen_teams: HashSet<String> = HashSet::new();
    let mut seen_users: HashSet<String> = HashSet::new();
    let mut seen_channels: HashSet<String> = HashSet::new();
    let mut seen_files: HashSet<String> = HashSet::new();
    let mut ch_members_by_cid: HashMap<String, HashSet<String>> = HashMap::new();
    let mut total_ch_memberships: usize = 0;
    let max_member_channels = limits.max_channels.saturating_mul(2);
    let max_members_per_ch = limits.max_users;
    let max_total_ch_memberships = if limits.max_users == usize::MAX {
        usize::MAX
    } else {
        200_000
    };
    let mut msg_occ_counter: HashMap<String, u32> = HashMap::new();

    let stable_mm_id = |prefix: &str, parts: &[&str]| -> String {
        let mut h = Sha256::new();
        h.update(prefix.as_bytes());
        for part in parts {
            h.update(b"\x1f");
            h.update(part.as_bytes());
        }
        let d = h.finalize();
        let mut hex = String::with_capacity(prefix.len() + 1 + 24);
        hex.push_str(prefix);
        hex.push('-');
        for b in &d[..12] {
            use std::fmt::Write as _;
            let _ = write!(&mut hex, "{b:02x}");
        }
        hex
    };

    let filter_norm = team_filter
        .map(str::trim)
        .filter(|s| !s.is_empty() && *s != "*");

    for line in jsonl.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let (v, _dom_acc) = match limits.parse_json_str_budgeted(trimmed, "Mattermost import.jsonl")
        {
            Ok(v) => v,
            Err(err) if is_fatal_parse_limit_err(&err) => return Err(err),
            Err(_) => {
                archive.push_warning_bounded(
                    "Skipped malformed JSONL line in Mattermost import.jsonl".into(),
                    &mut retained_acc,
                )?;
                continue;
            }
        };
        let Some(kind) = v.get("type").and_then(Value::as_str) else {
            continue;
        };
        match kind {
            "team" => {
                if let Some(t) = v.get("team")
                    && let Some(name) = t.get("name").and_then(Value::as_str)
                    && seen_teams.insert(name.to_string())
                {
                    let display = t
                        .get("display_name")
                        .and_then(Value::as_str)
                        .unwrap_or(name)
                        .to_string();
                    archive.push_team_budgeted(
                        NormalizedTeam {
                            name: name.to_string(),
                            display_name: display,
                        },
                        limits,
                        &mut retained_acc,
                    )?;
                }
            }
            "user" => {
                if let Some(u) = v.get("user")
                    && let Some(uname) = u.get("username").and_then(Value::as_str)
                    && seen_users.insert(uname.to_string())
                {
                    let first = u.get("first_name").and_then(Value::as_str).unwrap_or("");
                    let last = u.get("last_name").and_then(Value::as_str).unwrap_or("");
                    let full = format!("{first} {last}").trim().to_string();
                    let display = u
                        .get("nickname")
                        .and_then(Value::as_str)
                        .filter(|s| !s.trim().is_empty())
                        .map(str::to_string)
                        .or_else(|| (!full.is_empty()).then_some(full))
                        .unwrap_or_else(|| uname.to_string());
                    let roles = u.get("roles").and_then(Value::as_str).unwrap_or("");
                    let role = if roles.contains("system_admin") {
                        "admin"
                    } else {
                        "member"
                    };
                    let deactivated = u.get("delete_at").and_then(Value::as_i64).unwrap_or(0) > 0;
                    archive.push_user_budgeted(
                        NormalizedUser {
                            source_id: uname.to_string(),
                            username: uname.to_string(),
                            display_name: display,
                            email: u
                                .get("email")
                                .and_then(Value::as_str)
                                .filter(|s| !s.is_empty())
                                .map(str::to_string),
                            title: u
                                .get("position")
                                .and_then(Value::as_str)
                                .filter(|s| !s.is_empty())
                                .map(str::to_string),
                            role: role.into(),
                            deactivated,
                            is_member: !deactivated,
                        },
                        limits,
                        &mut retained_acc,
                    )?;
                    if let Some(teams_arr) = u.get("teams").and_then(Value::as_array) {
                        for tm in teams_arr {
                            let Some(tname) = tm.get("name").and_then(Value::as_str) else {
                                continue;
                            };
                            if let Some(f) = filter_norm
                                && tname != f
                            {
                                continue;
                            }
                            if let Some(chs_arr) = tm.get("channels").and_then(Value::as_array) {
                                for ch in chs_arr {
                                    if let Some(cname) = ch.get("name").and_then(Value::as_str) {
                                        add_mm_channel_member(
                                            &mut ch_members_by_cid,
                                            &mut total_ch_memberships,
                                            tname,
                                            cname,
                                            uname,
                                            max_member_channels,
                                            max_members_per_ch,
                                            max_total_ch_memberships,
                                            &mut retained_acc,
                                        )?;
                                    }
                                }
                            }
                        }
                    }
                }
            }
            "channel_member" => {
                if let Some(cm) = v.get("channel_member")
                    && let (Some(team), Some(ch), Some(user)) = (
                        cm.get("team").and_then(Value::as_str),
                        cm.get("channel").and_then(Value::as_str),
                        cm.get("user").and_then(Value::as_str),
                    )
                    && filter_norm.is_none_or(|f| team == f)
                {
                    add_mm_channel_member(
                        &mut ch_members_by_cid,
                        &mut total_ch_memberships,
                        team,
                        ch,
                        user,
                        max_member_channels,
                        max_members_per_ch,
                        max_total_ch_memberships,
                        &mut retained_acc,
                    )?;
                }
            }
            "channel" => {
                if let Some(c) = v.get("channel") {
                    let team = c.get("team").and_then(Value::as_str).unwrap_or("default");
                    if let Some(f) = filter_norm
                        && team != f
                    {
                        continue;
                    }
                    let Some(name) = c.get("name").and_then(Value::as_str) else {
                        continue;
                    };
                    let cid = format!("{team}/{name}");
                    if !seen_channels.insert(cid.clone()) {
                        continue;
                    }
                    let ctype = c.get("type").and_then(Value::as_str).unwrap_or("O");
                    let ch_kind = if ctype == "P" { "private" } else { "public" };
                    let topic = c
                        .get("header")
                        .or_else(|| c.get("purpose"))
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string();
                    archive.push_channel_budgeted(
                        NormalizedChannel {
                            source_id: cid,
                            team_name: Some(team.to_string()),
                            name: normalize_channel_slug(name, "channel"),
                            topic,
                            kind: ch_kind.into(),
                            visibility_verified: true,
                            category_name: None,
                            archived: false,
                            creator_source_id: None,
                            member_source_ids: Vec::new(),
                            dm_key: None,
                            created_at: Utc::now(),
                        },
                        limits,
                        &mut retained_acc,
                    )?;
                }
            }
            "direct_channel" => {
                if let Some(dc) = v.get("direct_channel")
                    && let Some(ms) = dc.get("members").and_then(Value::as_array)
                {
                    let mut members: Vec<String> = ms
                        .iter()
                        .filter_map(Value::as_str)
                        .map(str::to_string)
                        .collect();
                    members.sort();
                    if members.is_empty() {
                        continue;
                    }
                    let cid = format!("dm:{}", members.join(":"));
                    if seen_channels.insert(cid.clone()) {
                        archive.push_channel_budgeted(
                            NormalizedChannel {
                                source_id: cid.clone(),
                                team_name: None,
                                name: format!("dm-{}", members.join("-")),
                                topic: dc
                                    .get("header")
                                    .and_then(Value::as_str)
                                    .unwrap_or("")
                                    .to_string(),
                                kind: "direct".into(),
                                visibility_verified: true,
                                category_name: None,
                                archived: false,
                                creator_source_id: members.first().cloned(),
                                member_source_ids: members,
                                dm_key: Some(format!("mm:{cid}")),
                                created_at: Utc::now(),
                            },
                            limits,
                            &mut retained_acc,
                        )?;
                    }
                }
            }
            "post" | "direct_post" => {
                let obj = if kind == "post" {
                    v.get("post")
                } else {
                    v.get("direct_post")
                };
                let Some(p) = obj else { continue };
                let ch_source_id = if kind == "post" {
                    let team = p.get("team").and_then(Value::as_str).unwrap_or("default");
                    if let Some(f) = filter_norm
                        && team != f
                    {
                        continue;
                    }
                    let Some(ch) = p.get("channel").and_then(Value::as_str) else {
                        continue;
                    };
                    format!("{team}/{ch}")
                } else {
                    let mut members: Vec<String> = p
                        .get("channel_members")
                        .and_then(Value::as_array)
                        .map(|a| {
                            a.iter()
                                .filter_map(Value::as_str)
                                .map(str::to_string)
                                .collect()
                        })
                        .unwrap_or_default();
                    members.sort();
                    if members.is_empty() {
                        continue;
                    }
                    let cid = format!("dm:{}", members.join(":"));
                    if seen_channels.insert(cid.clone()) {
                        archive.push_channel_budgeted(
                            NormalizedChannel {
                                source_id: cid.clone(),
                                team_name: None,
                                name: format!("dm-{}", members.join("-")),
                                topic: String::new(),
                                kind: "direct".into(),
                                visibility_verified: true,
                                category_name: None,
                                archived: false,
                                creator_source_id: members.first().cloned(),
                                member_source_ids: members,
                                dm_key: Some(format!("mm:{cid}")),
                                created_at: Utc::now(),
                            },
                            limits,
                            &mut retained_acc,
                        )?;
                    }
                    cid
                };

                let mut push_post = |post_val: &Value, parent: Option<String>| -> Result<String> {
                    let sender = post_val
                        .get("user")
                        .and_then(Value::as_str)
                        .unwrap_or("mm_system")
                        .to_string();
                    let text = post_val
                        .get("message")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string();
                    let create_ms = post_val
                        .get("create_at")
                        .and_then(Value::as_i64)
                        .unwrap_or(0);
                    let create_ms_s = create_ms.to_string();
                    let base_key = stable_mm_id(
                        "mm-msg",
                        &[
                            &ch_source_id,
                            parent.as_deref().unwrap_or(""),
                            &sender,
                            &create_ms_s,
                            &text,
                        ],
                    );
                    let occ = msg_occ_counter.entry(base_key.clone()).or_insert(0);
                    *occ += 1;
                    let mid = if *occ == 1 {
                        base_key
                    } else {
                        format!("{base_key}-{}", *occ)
                    };
                    let created_at = if create_ms > 0 {
                        parse_epoch_ms(create_ms)
                    } else {
                        Utc::now()
                    };
                    let edited_at = post_val
                        .get("edit_at")
                        .and_then(Value::as_i64)
                        .filter(|&e| e > 0)
                        .map(parse_epoch_ms);
                    let pinned = post_val
                        .get("is_pinned")
                        .and_then(Value::as_bool)
                        .unwrap_or(false);

                    let mut att_refs = Vec::new();
                    if let Some(atts) = post_val.get("attachments").and_then(Value::as_array) {
                        for (att_idx, a) in atts.iter().enumerate() {
                            let Some(rel) = a.get("path").and_then(Value::as_str) else {
                                continue;
                            };
                            let clean_rel = rel.trim_start_matches('/');
                            let blob = entries
                                .get(&format!("data/{clean_rel}"))
                                .or_else(|| entries.get(clean_rel))
                                .cloned();
                            let idx_s = att_idx.to_string();
                            let fid =
                                stable_mm_id("mm-file", &[&ch_source_id, &mid, clean_rel, &idx_s]);
                            let fname = clean_rel.rsplit('/').next().unwrap_or("attachment");
                            att_refs.push(NormalizedAttachmentRef {
                                file_source_id: fid.clone(),
                                name: fname.to_string(),
                            });
                            if seen_files.insert(fid.clone()) {
                                archive.push_file_budgeted(
                                    NormalizedFile {
                                        source_id: fid,
                                        uploader_source_id: Some(sender.clone()),
                                        name: fname.to_string(),
                                        mime: guess_mime(fname),
                                        size: blob.as_ref().map(|b| b.len() as i64).unwrap_or(0),
                                        bytes: blob,
                                        remote_url: None,
                                        created_at,
                                    },
                                    limits,
                                    &mut retained_acc,
                                )?;
                            }
                        }
                    }

                    let mut reactions = Vec::new();
                    let mut rx_bytes_acc = 0u64;
                    if let Some(rxs) = post_val.get("reactions").and_then(Value::as_array) {
                        for r in rxs {
                            if reactions.len() >= MAX_REACTIONS_PER_MESSAGE {
                                break;
                            }
                            if let (Some(u), Some(e)) = (
                                r.get("user").and_then(Value::as_str),
                                r.get("emoji_name").and_then(Value::as_str),
                            ) {
                                let emoji = slack_emoji_to_unicode(e);
                                if emoji.is_empty() {
                                    continue;
                                }
                                let rdt = r
                                    .get("create_at")
                                    .and_then(Value::as_i64)
                                    .map(parse_epoch_ms)
                                    .unwrap_or(created_at);
                                if !push_reaction_budgeted(
                                    &mut reactions,
                                    u,
                                    &emoji,
                                    rdt,
                                    &mut rx_bytes_acc,
                                    &retained_acc,
                                )? {
                                    break;
                                }
                            }
                        }
                    }

                    archive.push_message_budgeted(
                        NormalizedMessage {
                            source_id: mid.clone(),
                            channel_source_id: ch_source_id.clone(),
                            parent_source_id: parent,
                            sender_source_id: sender,
                            text,
                            mention_source_user_ids: Vec::new(),
                            mention_all: false,
                            attachments: att_refs,
                            reactions,
                            pinned,
                            pinned_by_source_id: None,
                            extra_body: None,
                            created_at,
                            edited_at,
                        },
                        limits,
                        &mut retained_acc,
                    )?;
                    Ok(mid)
                };

                let root_id = push_post(p, None)?;
                if let Some(replies) = p.get("replies").and_then(Value::as_array) {
                    for rep in replies {
                        let _ = push_post(rep, Some(root_id.clone()))?;
                    }
                }
            }
            _ => {}
        }
    }

    for ch in &mut archive.channels {
        if let Some(mut ms_set) = ch_members_by_cid.remove(&ch.source_id) {
            if ch.member_source_ids.is_empty() {
                ch.member_source_ids = ms_set.into_iter().collect();
            } else {
                for existing in ch.member_source_ids.drain(..) {
                    ms_set.insert(existing);
                }
                ch.member_source_ids = ms_set.into_iter().collect();
            }
            ch.member_source_ids.sort();
        }
    }

    ensure!(
        !archive.channels.is_empty() || !archive.messages.is_empty(),
        "Mattermost import.jsonl contained no channels or posts"
    );
    // Compute instance fingerprint across all teams + users (independent of team_filter)
    // so sequential team imports from the same server share one instance scope while
    // distinct Mattermost servers remain isolated.
    let mut mm_tokens: Vec<String> = archive
        .teams
        .iter()
        .map(|t| format!("t:{}", t.name))
        .collect();
    for u in &archive.users {
        mm_tokens.push(format!(
            "u:{}:{}",
            u.username,
            u.email.as_deref().unwrap_or("")
        ));
    }
    mm_tokens.sort();
    mm_tokens.dedup();
    let mut h = Sha256::new();
    h.update(b"mattermost|inst|");
    for t in mm_tokens.iter().take(256) {
        h.update(t.as_bytes());
        h.update(b"\n");
    }
    archive.set_source_instance_id_budgeted(
        hex::encode(h.finalize())[..20].to_string(),
        &mut retained_acc,
    )?;
    drop(entries);
    archive.finish_budget(retained_acc, mem_guards)
}

// ============================================================================
// 3. Zulip `.tar.gz` Logical Export Parser (`realm.json` + `messages-*.json` + `uploads/`)
// ============================================================================

pub fn parse_zulip_targz(bytes: &[u8], topic_mode: &str) -> Result<NormalizedArchive> {
    parse_zulip_targz_with_limits(bytes, topic_mode, &ArchiveReadLimits::default())
}

pub fn parse_zulip_targz_with_limits(
    bytes: &[u8],
    topic_mode: &str,
    limits: &ArchiveReadLimits,
) -> Result<NormalizedArchive> {
    let (raw_entries, mem_guards) = read_targz_safe_with_limits(bytes, limits)?;
    let entries = strip_common_top_dir(raw_entries);
    let realm_bytes = entries
        .get("realm.json")
        .context("Zulip export archive missing `realm.json`")?;
    let (realm, realm_dom_acc) =
        limits.parse_json_value_budgeted(realm_bytes, "Zulip realm.json")?;

    let realm_ident = realm
        .get("zerver_realm")
        .and_then(Value::as_array)
        .and_then(|arr| arr.first())
        .and_then(|r| {
            r.get("uuid")
                .or_else(|| r.get("string_id"))
                .or_else(|| r.get("name"))
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
        })
        .unwrap_or_default();
    let mut archive = NormalizedArchive {
        source: "zulip".into(),
        ..Default::default()
    };
    let mut retained_acc = limits.new_retained_accountant();
    if !realm_ident.is_empty() {
        archive.set_source_instance_id_budgeted(realm_ident, &mut retained_acc)?;
    }
    let use_thread_mode = topic_mode != "flat";

    // Users (`zerver_userprofile`)
    if let Some(users) = realm.get("zerver_userprofile").and_then(Value::as_array) {
        for u in users {
            let Some(id) = u.get("id").and_then(Value::as_i64) else {
                continue;
            };
            let full_name = u
                .get("full_name")
                .and_then(Value::as_str)
                .unwrap_or("Zulip User")
                .to_string();
            let email = u
                .get("delivery_email")
                .or_else(|| u.get("email"))
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            let role_num = u.get("role").and_then(Value::as_i64).unwrap_or(400);
            let role = match role_num {
                100 => "owner",
                200 => "admin",
                _ => "member",
            };
            let active = u.get("is_active").and_then(Value::as_bool).unwrap_or(true);
            archive.push_user_budgeted(
                NormalizedUser {
                    source_id: id.to_string(),
                    username: email
                        .as_deref()
                        .and_then(|e| e.split('@').next())
                        .unwrap_or(&full_name)
                        .to_string(),
                    display_name: full_name,
                    email,
                    title: None,
                    role: role.into(),
                    deactivated: !active,
                    is_member: active,
                },
                limits,
                &mut retained_acc,
            )?;
        }
    }

    // Recipient ID -> (type: 1=DM, 2=Stream, 3=Huddle; type_id)
    let mut recipient_map: HashMap<i64, (i64, i64)> = HashMap::new();
    if let Some(recs) = realm.get("zerver_recipient").and_then(Value::as_array) {
        for r in recs {
            if let (Some(id), Some(tp), Some(tid)) = (
                r.get("id").and_then(Value::as_i64),
                r.get("type").and_then(Value::as_i64),
                r.get("type_id").and_then(Value::as_i64),
            ) {
                recipient_map.insert(id, (tp, tid));
            }
        }
    }

    // Subscriptions per recipient
    let mut rec_subs: HashMap<i64, Vec<String>> = HashMap::new();
    if let Some(subs) = realm.get("zerver_subscription").and_then(Value::as_array) {
        for s in subs {
            if s.get("active").and_then(Value::as_bool) == Some(false) {
                continue;
            }
            if let (Some(rec_id), Some(uid)) = (
                s.get("recipient").and_then(Value::as_i64),
                s.get("user_profile").and_then(Value::as_i64),
            ) {
                rec_subs.entry(rec_id).or_default().push(uid.to_string());
            }
        }
    }

    // Streams (`zerver_stream`)
    let mut stream_rec_id_by_stream: HashMap<i64, i64> = HashMap::new();
    for (&rid, &(tp, tid)) in &recipient_map {
        if tp == 2 {
            stream_rec_id_by_stream.insert(tid, rid);
        }
    }
    let mut stream_ids: HashSet<i64> = HashSet::new();
    if let Some(streams) = realm.get("zerver_stream").and_then(Value::as_array) {
        for s in streams {
            let Some(sid) = s.get("id").and_then(Value::as_i64) else {
                continue;
            };
            let name = s
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or("stream")
                .to_string();
            let desc = s
                .get("description")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let invite_only = s
                .get("invite_only")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let deactivated = s
                .get("deactivated")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let members = stream_rec_id_by_stream
                .get(&sid)
                .and_then(|rid| rec_subs.get(rid))
                .cloned()
                .unwrap_or_default();
            stream_ids.insert(sid);
            archive.push_channel_budgeted(
                NormalizedChannel {
                    source_id: format!("stream-{sid}"),
                    team_name: None,
                    name: normalize_channel_slug(&name, &format!("stream-{sid}")),
                    topic: desc,
                    kind: if invite_only { "private" } else { "public" }.into(),
                    visibility_verified: true,
                    category_name: None,
                    archived: deactivated,
                    creator_source_id: None,
                    member_source_ids: members,
                    dm_key: None,
                    created_at: s
                        .get("date_created")
                        .and_then(Value::as_f64)
                        .map(|f| parse_epoch_secs(f as i64))
                        .unwrap_or_else(Utc::now),
                },
                limits,
                &mut retained_acc,
            )?;
        }
    }
    // Release `realm.json` DOM + temporary budget before streaming `messages-*.json`.
    drop(realm);
    drop(realm_dom_acc);

    // Uploads (`uploads/` + optional `uploads/records.json`)
    let mut upload_by_path: HashMap<&str, (&str, Arc<[u8]>)> = HashMap::new();
    for (path, data) in &entries {
        if let Some(rel) = path.strip_prefix("uploads/")
            && rel != "records.json"
        {
            let fname = rel.rsplit('/').next().unwrap_or("upload");
            upload_by_path.insert(rel, (fname, Arc::clone(data)));
        }
    }
    let mut upload_records_name: HashMap<String, String> = HashMap::new();
    if let Some(rec_b) = entries.get("uploads/records.json") {
        match limits.parse_json_array_budgeted(rec_b, "Zulip uploads/records.json") {
            Ok((recs, _dom_acc)) => {
                for r in recs {
                    if let (Some(p), Some(n)) = (
                        r.get("path").and_then(Value::as_str),
                        r.get("name").and_then(Value::as_str),
                    ) {
                        upload_records_name.insert(p.to_string(), n.to_string());
                    }
                }
            }
            Err(err) if is_fatal_parse_limit_err(&err) => return Err(err),
            Err(_) => {}
        }
    }

    // Messages (`messages-*.json`) + Reactions (`zerver_reaction`)
    let mut msg_files: Vec<(&String, &Arc<[u8]>)> = entries
        .iter()
        .filter(|(k, _)| k.starts_with("messages-") && k.ends_with(".json"))
        .collect();
    msg_files.sort_by_key(|(k, _)| *k);

    struct ZulipRawMsg {
        id: i64,
        sender: String,
        recipient: i64,
        subject: String,
        content: String,
        created_at: DateTime<Utc>,
    }

    let mut reactions_by_msg: HashMap<i64, Vec<NormalizedReaction>> = HashMap::new();
    let mut raw_messages: Vec<ZulipRawMsg> = Vec::new();
    let mut staging_msg_acc = limits.new_temp_accountant();
    for (fname, data) in msg_files {
        let (doc, _dom_acc) = match limits.parse_json_value_budgeted(data, fname) {
            Ok(v) => v,
            Err(err) if is_fatal_parse_limit_err(&err) => return Err(err),
            Err(_) => continue,
        };
        if let Some(rxs) = doc.get("zerver_reaction").and_then(Value::as_array) {
            for r in rxs {
                if let (Some(mid), Some(uid), Some(ename)) = (
                    r.get("message").and_then(Value::as_i64),
                    r.get("user_profile").and_then(Value::as_i64),
                    r.get("emoji_name").and_then(Value::as_str),
                ) {
                    let emoji = slack_emoji_to_unicode(ename);
                    if emoji.is_empty() {
                        continue;
                    }
                    let entry = reactions_by_msg.entry(mid).or_default();
                    if entry.len() >= MAX_REACTIONS_PER_MESSAGE {
                        continue;
                    }
                    staging_msg_acc.charge(64u64.saturating_add(emoji.len() as u64))?;
                    entry.push(NormalizedReaction {
                        user_source_id: uid.to_string(),
                        emoji,
                        created_at: Utc::now(),
                    });
                }
            }
        }
        if let Some(ms) = doc.get("zerver_message").and_then(Value::as_array) {
            for m in ms {
                let Some(mid) = m.get("id").and_then(Value::as_i64) else {
                    continue;
                };
                ensure!(
                    raw_messages.len() < limits.max_messages,
                    "import_archive_too_large_for_online: Zulip message count exceeded online limit ({})",
                    limits.max_messages
                );
                let sender = m
                    .get("sender")
                    .and_then(Value::as_i64)
                    .map(|i| i.to_string())
                    .unwrap_or_else(|| "zulip_system".into());
                let recipient = m.get("recipient").and_then(Value::as_i64).unwrap_or(0);
                let subject = m
                    .get("subject")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .trim()
                    .to_string();
                let content = m
                    .get("content")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                let created_at = m
                    .get("date_sent")
                    .and_then(Value::as_f64)
                    .map(|f| parse_epoch_secs(f as i64))
                    .unwrap_or_else(Utc::now);
                staging_msg_acc.charge(
                    (std::mem::size_of::<ZulipRawMsg>() as u64)
                        .saturating_add(128)
                        .saturating_add(sender.len() as u64)
                        .saturating_add(subject.len() as u64)
                        .saturating_add(content.len() as u64),
                )?;
                raw_messages.push(ZulipRawMsg {
                    id: mid,
                    sender,
                    recipient,
                    subject,
                    content,
                    created_at,
                });
            }
        }
    }
    raw_messages.sort_by_key(|m| m.id);

    let mut topic_roots: HashMap<(String, String), String> = HashMap::new();
    let mut seen_dm_channels: HashSet<String> = HashSet::new();
    let mut seen_files: HashSet<String> = HashSet::new();

    for m in raw_messages {
        let mid = m.id;
        let sender = m.sender;
        let rec_id = m.recipient;
        let Some(&(rtype, rtid)) = recipient_map.get(&rec_id) else {
            continue;
        };
        let ch_source_id = if rtype == 2 && stream_ids.contains(&rtid) {
            format!("stream-{rtid}")
        } else if rtype == 1 {
            // 1:1 Direct Message: group strictly by unordered (sender, recipient_user) pair
            // so distinct senders messaging the same recipient never share one DM channel.
            let target_uid = rtid.to_string();
            let mut members = vec![sender.clone(), target_uid];
            members.sort();
            members.dedup();
            let cid = format!("dm-pair-{}", members.join(":"));
            if seen_dm_channels.insert(cid.clone()) {
                archive.push_channel_budgeted(
                    NormalizedChannel {
                        source_id: cid.clone(),
                        team_name: None,
                        name: format!("dm-{}", members.join("-")),
                        topic: String::new(),
                        kind: "direct".into(),
                        visibility_verified: true,
                        category_name: None,
                        archived: false,
                        creator_source_id: Some(sender.clone()),
                        member_source_ids: members.clone(),
                        dm_key: Some(format!("zulip:pair:{}", members.join(":"))),
                        created_at: Utc::now(),
                    },
                    limits,
                    &mut retained_acc,
                )?;
            }
            cid
        } else if rtype == 3 {
            // Group DM (Huddle): group strictly by canonical sorted participant set
            let mut members = rec_subs.get(&rec_id).cloned().unwrap_or_default();
            if !members.contains(&sender) {
                members.push(sender.clone());
            }
            members.sort();
            members.dedup();
            let cid = format!("dm-group-{}", members.join(":"));
            if seen_dm_channels.insert(cid.clone()) {
                archive.push_channel_budgeted(
                    NormalizedChannel {
                        source_id: cid.clone(),
                        team_name: None,
                        name: format!("dm-{}", members.join("-")),
                        topic: String::new(),
                        kind: "direct".into(),
                        visibility_verified: true,
                        category_name: None,
                        archived: false,
                        creator_source_id: Some(sender.clone()),
                        member_source_ids: members.clone(),
                        dm_key: Some(format!("zulip:group:{}", members.join(":"))),
                        created_at: Utc::now(),
                    },
                    limits,
                    &mut retained_acc,
                )?;
            }
            cid
        } else {
            archive.push_warning_bounded(
                format!("Skipped Zulip message {mid} with unsupported recipient type {rtype}"),
                &mut retained_acc,
            )?;
            continue;
        };

        let topic = m.subject;
        let content = m.content.as_str();
        let created_at = m.created_at;
        let msg_source_id = format!("zulip-msg-{mid}");

        // Detect exact `/user_uploads/<rel_path>` references in O(len(content)) time
        // so short relative paths (e.g. `1/a.pdf`) never substring-match `21/a.pdf`.
        let mut att_refs = Vec::new();
        let mut seen_msg_atts: HashSet<&str> = HashSet::new();
        let mut scan = content;
        while let Some(pos) = scan.find("/user_uploads/") {
            let after = &scan[pos + "/user_uploads/".len()..];
            let tok_len = after
                .find(|c: char| {
                    c.is_whitespace() || matches!(c, ')' | ']' | '"' | '\'' | '>' | '<' | '#' | '?')
                })
                .unwrap_or(after.len());
            let rel_token = after[..tok_len].trim_end_matches(['.', ',', ';']);
            if !rel_token.is_empty()
                && seen_msg_atts.insert(rel_token)
                && let Some((def_name, blob)) = upload_by_path.get(rel_token)
            {
                let fname = upload_records_name
                    .get(rel_token)
                    .cloned()
                    .unwrap_or_else(|| (*def_name).to_string());
                att_refs.push(NormalizedAttachmentRef {
                    file_source_id: rel_token.to_string(),
                    name: fname.clone(),
                });
                if seen_files.insert(rel_token.to_string()) {
                    archive.push_file_budgeted(
                        NormalizedFile {
                            source_id: rel_token.to_string(),
                            uploader_source_id: Some(sender.clone()),
                            name: fname.clone(),
                            mime: guess_mime(&fname),
                            size: blob.len() as i64,
                            bytes: Some(Arc::clone(blob)),
                            remote_url: None,
                            created_at,
                        },
                        limits,
                        &mut retained_acc,
                    )?;
                }
            }
            scan = &after[tok_len..];
        }

        let (parent_source_id, final_text) = if rtype == 2 && !topic.is_empty() {
            if use_thread_mode {
                let key = (ch_source_id.clone(), topic.clone());
                if let Some(root_id) = topic_roots.get(&key) {
                    (Some(root_id.clone()), content.to_string())
                } else {
                    topic_roots.insert(key, msg_source_id.clone());
                    (None, format!("**[{topic}]**\n{content}"))
                }
            } else {
                (None, format!("**[{topic}]** {content}"))
            }
        } else {
            (None, content.to_string())
        };

        archive.push_message_budgeted(
            NormalizedMessage {
                source_id: msg_source_id,
                channel_source_id: ch_source_id,
                parent_source_id,
                sender_source_id: sender,
                text: final_text,
                mention_source_user_ids: Vec::new(),
                mention_all: false,
                attachments: att_refs,
                reactions: reactions_by_msg.remove(&mid).unwrap_or_default(),
                pinned: false,
                pinned_by_source_id: None,
                extra_body: None,
                created_at,
                edited_at: None,
            },
            limits,
            &mut retained_acc,
        )?;
    }
    drop(staging_msg_acc);

    ensure!(
        !archive.channels.is_empty(),
        "Zulip realm.json contained no streams or channels"
    );
    if archive.source_instance_id.is_empty() {
        let inst = compute_archive_instance_fingerprint(&archive);
        archive.set_source_instance_id_budgeted(inst, &mut retained_acc)?;
    }
    drop(entries);
    archive.finish_budget(retained_acc, mem_guards)
}

// ============================================================================
// 4. Rocket.Chat Dual Parser (Official Flat CSV ZIP + JSON Export ZIP)
// ============================================================================

pub fn parse_rocketchat_zip(bytes: &[u8]) -> Result<NormalizedArchive> {
    parse_rocketchat_zip_with_limits(bytes, &ArchiveReadLimits::default())
}

pub fn parse_rocketchat_zip_with_limits(
    bytes: &[u8],
    limits: &ArchiveReadLimits,
) -> Result<NormalizedArchive> {
    let (raw_entries, mem_guards) = read_zip_safe_with_limits(bytes, limits)?;
    let entries = strip_common_top_dir(raw_entries);
    let (archive, retained_acc) =
        if entries.contains_key("users.csv") || entries.contains_key("channels.csv") {
            parse_rocketchat_csv(&entries, limits)?
        } else {
            parse_rocketchat_json(&entries, limits)?
        };
    drop(entries);
    archive.finish_budget(retained_acc, mem_guards)
}

fn parse_rocketchat_csv(
    entries: &BTreeMap<String, Arc<[u8]>>,
    limits: &ArchiveReadLimits,
) -> Result<(NormalizedArchive, MemoryAccountant)> {
    let mut archive = NormalizedArchive {
        source: "rocketchat".into(),
        ..Default::default()
    };
    let mut retained_acc = limits.new_retained_accountant();

    if let Some(ub) = entries.get("users.csv") {
        let txt = std::str::from_utf8(ub).context("users.csv is not UTF-8")?;
        let (rows, _csv_acc) = parse_csv_rows_budgeted(txt, limits)?;
        for (idx, r) in rows.into_iter().enumerate() {
            if r.is_empty() {
                continue;
            }
            if idx == 0 && r[0].eq_ignore_ascii_case("username") {
                continue;
            }
            let uname = r[0].trim().to_string();
            if uname.is_empty() {
                continue;
            }
            let email = r
                .get(1)
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty());
            let name = r
                .get(2)
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| uname.clone());
            archive.push_user_budgeted(
                NormalizedUser {
                    source_id: uname.clone(),
                    username: uname,
                    display_name: name,
                    email,
                    title: None,
                    role: "member".into(),
                    deactivated: false,
                    is_member: true,
                },
                limits,
                &mut retained_acc,
            )?;
        }
    }

    let mut ch_by_name: HashMap<String, String> = HashMap::new();
    if let Some(cb) = entries.get("channels.csv") {
        let txt = std::str::from_utf8(cb).context("channels.csv is not UTF-8")?;
        let (rows, _csv_acc) = parse_csv_rows_budgeted(txt, limits)?;
        for (idx, r) in rows.into_iter().enumerate() {
            if r.is_empty() {
                continue;
            }
            if idx == 0
                && (r[0].eq_ignore_ascii_case("name") || r[0].eq_ignore_ascii_case("channel name"))
            {
                continue;
            }
            let raw_name = r[0].trim();
            if raw_name.is_empty() {
                continue;
            }
            let creator = r
                .get(1)
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty());
            let kind_raw = r
                .get(2)
                .map(|s| s.trim().to_ascii_lowercase())
                .unwrap_or_else(|| "public".into());
            let kind = match kind_raw.as_str() {
                "private" | "p" => "private",
                "direct" | "d" => "direct",
                _ => "public",
            };
            let members: Vec<String> = r
                .get(3)
                .map(|s| {
                    s.split(';')
                        .map(str::trim)
                        .filter(|x| !x.is_empty())
                        .map(str::to_string)
                        .collect()
                })
                .unwrap_or_default();
            let cid = raw_name.to_string();
            ch_by_name.insert(raw_name.to_ascii_lowercase(), cid.clone());
            archive.push_channel_budgeted(
                NormalizedChannel {
                    source_id: cid,
                    team_name: None,
                    name: normalize_channel_slug(raw_name, "channel"),
                    topic: String::new(),
                    kind: kind.into(),
                    visibility_verified: true,
                    category_name: None,
                    archived: false,
                    creator_source_id: creator,
                    member_source_ids: members,
                    dm_key: None,
                    created_at: Utc::now(),
                },
                limits,
                &mut retained_acc,
            )?;
        }
    }

    let mut msg_seq = 0usize;
    for (path, data) in entries {
        if !path.ends_with(".csv") || path == "users.csv" || path == "channels.csv" {
            continue;
        }
        let ch_key = path
            .split('/')
            .next()
            .unwrap_or(path)
            .trim_end_matches(".csv")
            .to_ascii_lowercase();
        let ch_id = if let Some(existing) = ch_by_name.get(&ch_key).cloned() {
            existing
        } else {
            let slug = normalize_channel_slug(&ch_key, "imported");
            archive.push_warning_bounded(
                format!(
                    "Rocket.Chat CSV channel `{slug}` was not declared in channels.csv; visibility is unverified and defaults to skipped."
                ),
                &mut retained_acc,
            )?;
            archive.push_channel_budgeted(
                NormalizedChannel {
                    source_id: slug.clone(),
                    team_name: None,
                    name: slug.clone(),
                    topic: String::new(),
                    kind: "public".into(),
                    visibility_verified: false,
                    category_name: None,
                    archived: false,
                    creator_source_id: None,
                    member_source_ids: Vec::new(),
                    dm_key: None,
                    created_at: Utc::now(),
                },
                limits,
                &mut retained_acc,
            )?;
            ch_by_name.insert(ch_key.clone(), slug.clone());
            slug
        };
        let Ok(txt) = std::str::from_utf8(data) else {
            continue;
        };
        let (rows, _csv_acc) = parse_csv_rows_budgeted(txt, limits)?;
        for (idx, r) in rows.into_iter().enumerate() {
            if r.len() < 3 {
                continue;
            }
            if idx == 0 && r[0].eq_ignore_ascii_case("username") {
                continue;
            }
            msg_seq += 1;
            let sender = r[0].trim().to_string();
            let created_at = parse_iso_or_epoch(&r[1]);
            let text = r[2].clone();
            let explicit_id = r
                .get(3)
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty());
            let tmid = r
                .get(4)
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty());
            let source_id = explicit_id.unwrap_or_else(|| format!("rc-csv-{msg_seq}"));
            archive.push_message_budgeted(
                NormalizedMessage {
                    source_id,
                    channel_source_id: ch_id.clone(),
                    parent_source_id: tmid,
                    sender_source_id: sender,
                    text,
                    mention_source_user_ids: Vec::new(),
                    mention_all: false,
                    attachments: Vec::new(),
                    reactions: Vec::new(),
                    pinned: false,
                    pinned_by_source_id: None,
                    extra_body: None,
                    created_at,
                    edited_at: None,
                },
                limits,
                &mut retained_acc,
            )?;
        }
    }

    ensure!(
        !archive.channels.is_empty(),
        "Rocket.Chat CSV ZIP contained no channels"
    );
    if archive.source_instance_id.is_empty() {
        let inst = compute_archive_instance_fingerprint(&archive);
        archive.set_source_instance_id_budgeted(inst, &mut retained_acc)?;
    }
    Ok((archive, retained_acc))
}

fn parse_rocketchat_json(
    entries: &BTreeMap<String, Arc<[u8]>>,
    limits: &ArchiveReadLimits,
) -> Result<(NormalizedArchive, MemoryAccountant)> {
    let mut archive = NormalizedArchive {
        source: "rocketchat".into(),
        ..Default::default()
    };
    let mut retained_acc = limits.new_retained_accountant();

    if let Some(ub) = entries.get("users.json") {
        let (arr, _dom_acc) = limits.parse_json_array_budgeted(ub, "Rocket.Chat users.json")?;
        for u in arr {
            let id = u
                .get("_id")
                .or_else(|| u.get("id"))
                .and_then(Value::as_str)
                .unwrap_or("");
            let uname = u
                .get("username")
                .and_then(Value::as_str)
                .unwrap_or(id)
                .to_string();
            if uname.is_empty() {
                continue;
            }
            let email = u
                .get("emails")
                .and_then(Value::as_array)
                .and_then(|a| a.first())
                .and_then(|e| e.get("address"))
                .and_then(Value::as_str)
                .or_else(|| u.get("email").and_then(Value::as_str))
                .map(str::to_string);
            let active = u.get("active").and_then(Value::as_bool).unwrap_or(true);
            archive.push_user_budgeted(
                NormalizedUser {
                    source_id: if id.is_empty() {
                        uname.clone()
                    } else {
                        id.to_string()
                    },
                    username: uname.clone(),
                    display_name: u
                        .get("name")
                        .and_then(Value::as_str)
                        .unwrap_or(&uname)
                        .to_string(),
                    email,
                    title: None,
                    role: "member".into(),
                    deactivated: !active,
                    is_member: active,
                },
                limits,
                &mut retained_acc,
            )?;
        }
    }

    let rooms_bytes = entries
        .get("channels.json")
        .or_else(|| entries.get("rooms.json"))
        .context("Rocket.Chat JSON ZIP missing channels.json or rooms.json")?;
    let (rooms, _rooms_dom_acc) =
        limits.parse_json_array_budgeted(rooms_bytes, "Rocket.Chat rooms.json")?;
    for r in rooms {
        let Some(rid) = r.get("_id").or_else(|| r.get("id")).and_then(Value::as_str) else {
            continue;
        };
        let t = r.get("t").and_then(Value::as_str).unwrap_or("c");
        let kind = match t {
            "p" => "private",
            "d" => "direct",
            _ => "public",
        };
        let name = r
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or(rid)
            .to_string();
        let members: Vec<String> = r
            .get("members")
            .or_else(|| r.get("uids"))
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(Value::as_str)
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default();
        archive.push_channel_budgeted(
            NormalizedChannel {
                source_id: rid.to_string(),
                team_name: None,
                name: normalize_channel_slug(&name, rid),
                topic: r
                    .get("topic")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string(),
                kind: kind.into(),
                visibility_verified: true,
                category_name: None,
                archived: r.get("archived").and_then(Value::as_bool).unwrap_or(false),
                creator_source_id: None,
                member_source_ids: members,
                dm_key: (kind == "direct").then(|| format!("rc:{rid}")),
                created_at: Utc::now(),
            },
            limits,
            &mut retained_acc,
        )?;
    }

    let mut file_seq = 0usize;
    let mut seen_rc_files: HashSet<String> = HashSet::new();
    for (path, data) in entries {
        if !path.ends_with(".json")
            || matches!(path.as_str(), "users.json" | "channels.json" | "rooms.json")
        {
            continue;
        }
        let (arr, _dom_acc) = match limits.parse_json_array_budgeted(data, path) {
            Ok(v) => v,
            Err(err) if is_fatal_parse_limit_err(&err) => return Err(err),
            Err(_) => continue,
        };
        for m in arr {
            let Some(mid) = m.get("_id").or_else(|| m.get("id")).and_then(Value::as_str) else {
                continue;
            };
            let Some(rid) = m.get("rid").and_then(Value::as_str) else {
                continue;
            };
            let sender = m
                .get("u")
                .and_then(|u| u.get("_id").or_else(|| u.get("username")))
                .and_then(Value::as_str)
                .unwrap_or("rc_system")
                .to_string();
            let text = m
                .get("msg")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let tmid = m
                .get("tmid")
                .and_then(Value::as_str)
                .filter(|t| *t != mid)
                .map(str::to_string);
            let created_at = m
                .get("ts")
                .and_then(|v| {
                    v.as_str()
                        .map(parse_iso_or_epoch)
                        .or_else(|| {
                            v.get("$date")
                                .and_then(Value::as_str)
                                .map(parse_iso_or_epoch)
                        })
                        .or_else(|| v.as_i64().map(parse_epoch_ms))
                })
                .unwrap_or_else(Utc::now);
            let pinned = m.get("pinned").and_then(Value::as_bool).unwrap_or(false);

            let mut reactions = Vec::new();
            let mut rx_bytes_acc = 0u64;
            if let Some(rmap) = m.get("reactions").and_then(Value::as_object) {
                for (emoji_key, val) in rmap {
                    if reactions.len() >= MAX_REACTIONS_PER_MESSAGE {
                        break;
                    }
                    let em = slack_emoji_to_unicode(emoji_key);
                    if em.is_empty() {
                        continue;
                    }
                    if let Some(us) = val.get("usernames").and_then(Value::as_array) {
                        for u in us
                            .iter()
                            .filter_map(Value::as_str)
                            .take(MAX_USERS_PER_REACTION)
                        {
                            if !push_reaction_budgeted(
                                &mut reactions,
                                u,
                                &em,
                                created_at,
                                &mut rx_bytes_acc,
                                &retained_acc,
                            )? {
                                break;
                            }
                        }
                    }
                }
            }

            let mut att_refs = Vec::new();
            if let Some(f) = m.get("file")
                && let Some(fname) = f.get("name").and_then(Value::as_str)
            {
                let fid_raw = f.get("_id").and_then(Value::as_str).unwrap_or("");
                file_seq += 1;
                let fid = if fid_raw.is_empty() {
                    format!("rc-file-{file_seq}")
                } else {
                    fid_raw.to_string()
                };
                let blob = if !fid_raw.is_empty() {
                    entries
                        .get(&format!("uploads/{fid_raw}"))
                        .or_else(|| entries.get(&format!("uploads/{fid_raw}/{fname}")))
                        .cloned()
                } else {
                    entries.get(&format!("uploads/{fname}")).cloned()
                };
                att_refs.push(NormalizedAttachmentRef {
                    file_source_id: fid.clone(),
                    name: fname.to_string(),
                });
                if seen_rc_files.insert(fid.clone()) {
                    archive.push_file_budgeted(
                        NormalizedFile {
                            source_id: fid,
                            uploader_source_id: Some(sender.clone()),
                            name: fname.to_string(),
                            mime: f
                                .get("type")
                                .and_then(Value::as_str)
                                .map(str::to_string)
                                .unwrap_or_else(|| guess_mime(fname)),
                            size: blob.as_ref().map(|b| b.len() as i64).unwrap_or(0),
                            bytes: blob,
                            remote_url: None,
                            created_at,
                        },
                        limits,
                        &mut retained_acc,
                    )?;
                }
            }

            archive.push_message_budgeted(
                NormalizedMessage {
                    source_id: mid.to_string(),
                    channel_source_id: rid.to_string(),
                    parent_source_id: tmid,
                    sender_source_id: sender,
                    text,
                    mention_source_user_ids: Vec::new(),
                    mention_all: false,
                    attachments: att_refs,
                    reactions,
                    pinned,
                    pinned_by_source_id: None,
                    extra_body: None,
                    created_at,
                    edited_at: None,
                },
                limits,
                &mut retained_acc,
            )?;
        }
    }
    if archive.source_instance_id.is_empty() {
        let inst = compute_archive_instance_fingerprint(&archive);
        archive.set_source_instance_id_budgeted(inst, &mut retained_acc)?;
    }
    Ok((archive, retained_acc))
}

// ============================================================================
// 5. Discord (`DiscordChatExporter`) JSON / Multi-Channel ZIP Parser
// ============================================================================

pub fn parse_discord_archive(bytes: &[u8]) -> Result<NormalizedArchive> {
    parse_discord_archive_with_limits(bytes, &ArchiveReadLimits::default())
}

pub fn parse_discord_archive_with_limits(
    bytes: &[u8],
    limits: &ArchiveReadLimits,
) -> Result<NormalizedArchive> {
    let mut mem_guards = Vec::new();
    let mut archive = NormalizedArchive {
        source: "discord".into(),
        ..Default::default()
    };
    let mut retained_acc = limits.new_retained_accountant();
    let mut seen_users: HashSet<String> = HashSet::new();
    let mut seen_guilds: HashSet<String> = HashSet::new();
    let mut warned_discord_perms = false;
    let mut seen_cats: HashSet<String> = HashSet::new();
    let mut seen_files: HashSet<String> = HashSet::new();

    enum DiscordJsonBuf<'a> {
        Borrowed(&'a [u8]),
        Owned(Arc<[u8]>),
    }
    impl AsRef<[u8]> for DiscordJsonBuf<'_> {
        fn as_ref(&self) -> &[u8] {
            match self {
                Self::Borrowed(b) => b,
                Self::Owned(a) => a.as_ref(),
            }
        }
    }

    // Stream-parse Discord channel JSON files one at a time so we never hold every channel's
    // `serde_json::Value` DOM simultaneously in RAM (and zero-copy borrow single JSON inputs).
    let (json_sources, media_entries, single_raw_json) = if bytes.starts_with(b"PK\x03\x04") {
        let (raw_entries, guards) = read_zip_safe_with_limits(bytes, limits)?;
        mem_guards.extend(guards);
        let entries = strip_common_top_dir(raw_entries);
        let mut sources = Vec::new();
        let mut media: BTreeMap<String, Arc<[u8]>> = BTreeMap::new();
        for (path, data) in entries {
            if path.ends_with(".json") {
                let doc_dir = path
                    .rsplit_once('/')
                    .map(|(d, _)| d.to_string())
                    .unwrap_or_default();
                sources.push((doc_dir, DiscordJsonBuf::Owned(data)));
            } else {
                media.insert(path, data);
            }
        }
        (sources, media, false)
    } else {
        (
            vec![(String::new(), DiscordJsonBuf::Borrowed(bytes))],
            BTreeMap::new(),
            true,
        )
    };

    let mut parsed_channel_docs = 0usize;
    for (doc_dir, raw_json) in json_sources {
        let (doc, _dom_acc) =
            match limits.parse_json_value_budgeted(raw_json.as_ref(), "DiscordChatExporter JSON") {
                Ok(v) => v,
                Err(err) if is_fatal_parse_limit_err(&err) => return Err(err),
                Err(err) if single_raw_json => {
                    return Err(err).context("invalid DiscordChatExporter JSON document");
                }
                Err(_) => continue,
            };
        if !single_raw_json && (doc.get("channel").is_none() || doc.get("messages").is_none()) {
            continue;
        }
        parsed_channel_docs += 1;
        let Some(ch) = doc.get("channel") else {
            continue;
        };
        let guild_id = doc
            .get("guild")
            .and_then(|g| g.get("id"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty() && *s != "0");
        if let Some(gid) = guild_id
            && seen_guilds.len() < 64
        {
            seen_guilds.insert(truncate_utf8_bytes(gid, MAX_SOURCE_INSTANCE_ID_BYTES).to_string());
        }
        let ch_kind_opt: Option<&'static str> = match ch.get("type") {
            Some(Value::String(s)) => match s.as_str() {
                "GuildText" | "GuildTextChat" | "GuildNews" | "GuildAnnouncement"
                | "GuildPublicThread" | "PublicThread" | "GuildNewsThread"
                | "AnnouncementThread" | "GuildForum" | "GuildVoice" | "GuildVoiceChat"
                | "GuildStageVoice"
                    if guild_id.is_some() =>
                {
                    Some("public")
                }
                "GuildPrivateThread" | "PrivateThread" if guild_id.is_some() => Some("private"),
                "DirectTextChat"
                | "DirectMessage"
                | "DirectGroupTextChat"
                | "GroupDirectMessage" => Some("direct"),
                _ => None,
            },
            Some(Value::Number(n)) => match n.as_i64() {
                Some(0 | 2 | 5 | 10 | 11 | 13 | 15) if guild_id.is_some() => Some("public"),
                Some(12) if guild_id.is_some() => Some("private"),
                Some(1 | 3) => Some("direct"),
                _ => None,
            },
            _ => None,
        };
        let Some(ch_kind) = ch_kind_opt else {
            let cname_warn: String = ch
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or("unknown")
                .chars()
                .take(80)
                .collect();
            archive.push_warning_bounded(
                format!(
                    "Skipped Discord channel `{cname_warn}` with unsupported or unverifiable visibility type"
                ),
                &mut retained_acc,
            )?;
            continue;
        };
        let cid = ch
            .get("id")
            .and_then(Value::as_str)
            .unwrap_or("discord-ch")
            .to_string();
        let cname = ch
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or("general")
            .to_string();
        let topic = ch
            .get("topic")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let category = ch
            .get("category")
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
            .map(str::to_string);
        if let Some(ref cat_name) = category
            && seen_cats.insert(cat_name.clone())
        {
            archive.push_category_budgeted(
                NormalizedCategory {
                    source_id: ch
                        .get("categoryId")
                        .and_then(Value::as_str)
                        .unwrap_or(cat_name)
                        .to_string(),
                    name: cat_name.clone(),
                },
                limits,
                &mut retained_acc,
            )?;
        }

        let mut ch_members = Vec::new();
        let mut ch_member_set = HashSet::new();

        if let Some(msgs) = doc.get("messages").and_then(Value::as_array) {
            for m in msgs {
                let Some(mid) = m.get("id").and_then(Value::as_str) else {
                    continue;
                };
                let author = m.get("author");
                let aid = author
                    .and_then(|a| a.get("id"))
                    .and_then(Value::as_str)
                    .unwrap_or("discord_user")
                    .to_string();
                let aname = author
                    .and_then(|a| a.get("nickname").or_else(|| a.get("name")))
                    .and_then(Value::as_str)
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or("Discord Member")
                    .to_string();
                let uname = author
                    .and_then(|a| a.get("name"))
                    .and_then(Value::as_str)
                    .unwrap_or(&aid)
                    .to_string();
                if seen_users.insert(aid.clone()) {
                    archive.push_user_budgeted(
                        NormalizedUser {
                            source_id: aid.clone(),
                            username: uname,
                            display_name: aname,
                            email: None,
                            title: None,
                            role: "member".into(),
                            deactivated: false,
                            is_member: true,
                        },
                        limits,
                        &mut retained_acc,
                    )?;
                }
                if ch_member_set.insert(aid.clone()) {
                    ch_members.push(aid.clone());
                }

                let text = m
                    .get("content")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                let created_at = m
                    .get("timestamp")
                    .and_then(Value::as_str)
                    .map(parse_iso_or_epoch)
                    .unwrap_or_else(Utc::now);
                let edited_at = m
                    .get("timestampEdited")
                    .and_then(Value::as_str)
                    .map(parse_iso_or_epoch);
                let pinned = m.get("isPinned").and_then(Value::as_bool).unwrap_or(false);
                let parent_source_id = m
                    .get("reference")
                    .and_then(|r| r.get("messageId"))
                    .or_else(|| m.get("reply").and_then(|r| r.get("id")))
                    .and_then(Value::as_str)
                    .map(str::to_string);

                let mut att_refs = Vec::new();
                if let Some(atts) = m.get("attachments").and_then(Value::as_array) {
                    for a in atts {
                        let fid = a
                            .get("id")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_string();
                        if fid.is_empty() {
                            continue;
                        }
                        let fname = a
                            .get("fileName")
                            .and_then(Value::as_str)
                            .unwrap_or(&fid)
                            .to_string();
                        let url = a.get("url").and_then(Value::as_str).unwrap_or("");
                        let size = a.get("fileSizeBytes").and_then(Value::as_i64).unwrap_or(0);
                        let rel = url.trim_start_matches("./");
                        let local_blob = media_entries
                            .get(rel)
                            .or_else(|| {
                                (!doc_dir.is_empty())
                                    .then(|| media_entries.get(&format!("{doc_dir}/{rel}")))
                                    .flatten()
                            })
                            .or_else(|| {
                                sanitize_archive_path(rel).ok().and_then(|clean_rel| {
                                    media_entries.get(&clean_rel).or_else(|| {
                                        (!doc_dir.is_empty())
                                            .then(|| {
                                                media_entries.get(&format!("{doc_dir}/{clean_rel}"))
                                            })
                                            .flatten()
                                    })
                                })
                            })
                            .cloned();
                        let remote_url = (url.starts_with("https://")
                            && url.len() <= MAX_REMOTE_ATTACHMENT_URL_BYTES
                            && local_blob.is_none())
                        .then(|| url.to_string());
                        att_refs.push(NormalizedAttachmentRef {
                            file_source_id: fid.clone(),
                            name: fname.clone(),
                        });
                        if seen_files.insert(fid.clone()) {
                            archive.push_file_budgeted(
                                NormalizedFile {
                                    source_id: fid,
                                    uploader_source_id: Some(aid.clone()),
                                    name: fname.clone(),
                                    mime: guess_mime(&fname),
                                    size: local_blob
                                        .as_ref()
                                        .map(|b| b.len() as i64)
                                        .unwrap_or(size),
                                    bytes: local_blob,
                                    remote_url,
                                    created_at,
                                },
                                limits,
                                &mut retained_acc,
                            )?;
                        }
                    }
                }

                let mut reactions = Vec::new();
                let mut rx_bytes_acc = 0u64;
                if let Some(rxs) = m.get("reactions").and_then(Value::as_array) {
                    for r in rxs {
                        if reactions.len() >= MAX_REACTIONS_PER_MESSAGE {
                            break;
                        }
                        let emoji = r
                            .get("emoji")
                            .and_then(|e| e.get("name"))
                            .and_then(Value::as_str)
                            .map(slack_emoji_to_unicode)
                            .unwrap_or_default();
                        if emoji.is_empty() {
                            continue;
                        }
                        if let Some(us) = r.get("users").and_then(Value::as_array) {
                            for u in us.iter().take(MAX_USERS_PER_REACTION) {
                                if let Some(uid) = u.get("id").and_then(Value::as_str)
                                    && !push_reaction_budgeted(
                                        &mut reactions,
                                        uid,
                                        &emoji,
                                        created_at,
                                        &mut rx_bytes_acc,
                                        &retained_acc,
                                    )?
                                {
                                    break;
                                }
                            }
                        } else {
                            let _ = push_reaction_budgeted(
                                &mut reactions,
                                &aid,
                                &emoji,
                                created_at,
                                &mut rx_bytes_acc,
                                &retained_acc,
                            )?;
                        }
                    }
                }

                archive.push_message_budgeted(
                    NormalizedMessage {
                        source_id: mid.to_string(),
                        channel_source_id: cid.clone(),
                        parent_source_id,
                        sender_source_id: aid,
                        text,
                        mention_source_user_ids: Vec::new(),
                        mention_all: false,
                        attachments: att_refs,
                        reactions,
                        pinned,
                        pinned_by_source_id: None,
                        extra_body: None,
                        created_at,
                        edited_at,
                    },
                    limits,
                    &mut retained_acc,
                )?;
            }
        }

        // Discord guild channel visibility is governed by VIEW_CHANNEL permission overwrites
        // which DiscordChatExporter exports do not reliably include. Mark guild `public` candidates
        // as `visibility_verified = false` so they default to SKIPPED until explicitly reviewed.
        let visibility_verified = ch_kind != "public";
        if !visibility_verified && !warned_discord_perms {
            warned_discord_perms = true;
            archive.push_warning_bounded(
                "Discord exports do not include VIEW_CHANNEL role permission overwrites; guild channels default to skipped until explicitly reviewed."
                    .into(),
                &mut retained_acc,
            )?;
        }
        let dm_key = (ch_kind == "direct").then(|| format!("discord:{cid}"));
        archive.push_channel_budgeted(
            NormalizedChannel {
                source_id: cid,
                team_name: None,
                name: normalize_channel_slug(&cname, "discord"),
                topic,
                kind: ch_kind.into(),
                visibility_verified,
                category_name: if ch_kind == "public" { category } else { None },
                archived: false,
                creator_source_id: ch_members.first().cloned(),
                member_source_ids: ch_members,
                dm_key,
                created_at: Utc::now(),
            },
            limits,
            &mut retained_acc,
        )?;
    }

    ensure!(
        parsed_channel_docs > 0,
        "Discord archive contained no DiscordChatExporter channel JSON files"
    );
    ensure!(
        !archive.channels.is_empty(),
        "Discord archive contained no supported channels with verifiable visibility"
    );
    let inst_id = if !seen_guilds.is_empty() {
        let mut gids: Vec<String> = seen_guilds.into_iter().collect();
        gids.sort();
        format!("guild:{}", gids.join(","))
    } else {
        compute_archive_instance_fingerprint(&archive)
    };
    archive.set_source_instance_id_budgeted(inst_id, &mut retained_acc)?;

    archive.finish_budget(retained_acc, mem_guards)
}

// ============================================================================
// 6. OarChat Native Archive Parser (`.oar.tar.gz` / `.oar.tar.gz.enc`)
// ============================================================================

fn parse_jsonl_slice_budgeted<T: for<'de> Deserialize<'de>>(
    bytes: &[u8],
    label: &str,
    limits: &ArchiveReadLimits,
    staging_acc: &mut MemoryAccountant,
    max_records: usize,
    out: &mut Vec<T>,
) -> Result<()> {
    let text = std::str::from_utf8(bytes)?;
    for line in text.lines() {
        let t = line.trim();
        if t.is_empty() {
            continue;
        }
        ensure!(
            out.len() < max_records,
            "import_archive_too_large_for_online: OarChat `{label}` record count exceeded online limit ({max_records})"
        );
        // Parse through `BudgetedValueSeed` first so nested JSON bombs inside fields such as
        // `ExportedMessage.body` are caught live by exact node-level accounting before allocating.
        let (val, dom_acc) = limits.parse_json_str_budgeted(t, label)?;
        let record_footprint = dom_acc
            .charged_total
            .max(std::mem::size_of::<T>() as u64 + 64);
        staging_acc.charge(record_footprint)?;
        let item: T = serde_json::from_value(val)?;
        drop(dom_acc);
        out.push(item);
    }
    Ok(())
}

/// Read either single-file `{stem}.jsonl` or sharded `{stem}.jsonl` + `{stem}-0002.jsonl`, ...
pub(crate) fn collect_sharded_jsonl<T: for<'de> Deserialize<'de>, B: AsRef<[u8]>>(
    entries: &BTreeMap<String, B>,
    stem: &str,
) -> Result<Vec<T>> {
    let limits = ArchiveReadLimits::default();
    let mut staging_acc = limits.new_temp_accountant();
    collect_sharded_jsonl_with_limits(entries, stem, &limits, &mut staging_acc, usize::MAX)
}

fn collect_sharded_jsonl_with_limits<T: for<'de> Deserialize<'de>, B: AsRef<[u8]>>(
    entries: &BTreeMap<String, B>,
    stem: &str,
    limits: &ArchiveReadLimits,
    staging_acc: &mut MemoryAccountant,
    max_records: usize,
) -> Result<Vec<T>> {
    let base = format!("{stem}.jsonl");
    let shard_prefix = format!("{stem}-");
    let mut out = Vec::new();
    if let Some(b) = entries.get(&base) {
        parse_jsonl_slice_budgeted::<T>(
            b.as_ref(),
            &base,
            limits,
            staging_acc,
            max_records,
            &mut out,
        )?;
    }
    let mut shards: Vec<(&String, &B)> = entries
        .iter()
        .filter(|(k, _)| k.starts_with(&shard_prefix) && k.ends_with(".jsonl"))
        .collect();
    shards.sort_by(|a, b| a.0.cmp(b.0));
    for (name, b) in shards {
        parse_jsonl_slice_budgeted::<T>(
            b.as_ref(),
            name,
            limits,
            staging_acc,
            max_records,
            &mut out,
        )?;
    }
    Ok(out)
}

pub fn parse_oarchat_archive(
    bytes: &[u8],
    passphrase: Option<&str>,
    allow_encrypted_preview_without_passphrase: bool,
) -> Result<NormalizedArchive> {
    parse_oarchat_archive_with_limits(
        bytes,
        passphrase,
        allow_encrypted_preview_without_passphrase,
        &ArchiveReadLimits::default(),
    )
}

pub fn parse_oarchat_archive_with_limits(
    bytes: &[u8],
    passphrase: Option<&str>,
    allow_encrypted_preview_without_passphrase: bool,
    limits: &ArchiveReadLimits,
) -> Result<NormalizedArchive> {
    let encrypted = is_encrypted_archive(bytes);
    let mut mem_guards = Vec::new();
    let mut decrypt_guards = Vec::new();
    let tar_gz: std::borrow::Cow<'_, [u8]> = if encrypted {
        match passphrase.map(str::trim).filter(|s| !s.is_empty()) {
            Some(pwd) => {
                // Compute exact plaintext byte size and reserve memory budget BEFORE allocating
                // or decrypting the OARENC1 payload!
                let plain_len = encrypted_archive_plaintext_len(bytes)? as u64;
                ensure!(
                    plain_len <= limits.max_total_uncompressed_bytes,
                    "archive_bomb_detected: encrypted OarChat archive plaintext ({plain_len} bytes) exceeds limit ({} bytes)",
                    limits.max_total_uncompressed_bytes
                );
                limits.reserve_bytes(plain_len, &mut decrypt_guards)?;
                let decrypted = decrypt_archive_with_limit(
                    bytes,
                    pwd,
                    usize::try_from(limits.max_total_uncompressed_bytes).unwrap_or(usize::MAX),
                )?;
                std::borrow::Cow::Owned(decrypted)
            }
            None if allow_encrypted_preview_without_passphrase => {
                return Ok(NormalizedArchive {
                    source: "oarchat".into(),
                    encrypted: true,
                    warnings: vec![
                        "OarChat archive is encrypted (OARENC1). Enter passphrase to verify manifest and preview channels."
                            .into(),
                    ],
                    ..Default::default()
                });
            }
            None => bail!("archive is encrypted (OARENC1); passphrase required"),
        }
    } else {
        std::borrow::Cow::Borrowed(bytes)
    };

    let (entries, guards) = read_targz_safe_with_limits(&tar_gz, limits)?;
    // Release decrypted tar.gz bytes & reservation immediately before parsing JSONL shards.
    drop(tar_gz);
    drop(decrypt_guards);
    mem_guards.extend(guards);
    let manifest_bytes = entries
        .get("manifest.json")
        .context("OarChat archive missing manifest.json")?;
    let (manifest_val, manifest_dom_acc) =
        limits.parse_json_value_budgeted(manifest_bytes, "OarChat manifest.json")?;
    let manifest: ExportManifest =
        serde_json::from_value(manifest_val).context("invalid OarChat manifest.json")?;
    drop(manifest_dom_acc);
    ensure!(
        manifest.schema_version == 1,
        "unsupported OarChat archive schema_version {}",
        manifest.schema_version
    );

    // Verify all SHA-256 checksums strictly before trusting any record.
    for (path, expected) in &manifest.file_checksums {
        let data = entries
            .get(path)
            .with_context(|| format!("OarChat archive missing checksummed file `{path}`"))?;
        let actual = hex::encode(Sha256::digest(data));
        ensure!(
            actual == *expected,
            "SHA-256 checksum mismatch for `{path}`"
        );
    }

    let mut staging_acc = limits.new_temp_accountant();
    let users: Vec<ExportedUser> = collect_sharded_jsonl_with_limits(
        &entries,
        "data/users",
        limits,
        &mut staging_acc,
        limits.max_users,
    )?;
    let channels: Vec<ExportedChannel> = collect_sharded_jsonl_with_limits(
        &entries,
        "data/channels",
        limits,
        &mut staging_acc,
        limits.max_channels,
    )?;
    let messages: Vec<ExportedMessage> = collect_sharded_jsonl_with_limits(
        &entries,
        "data/messages",
        limits,
        &mut staging_acc,
        limits.max_messages,
    )?;
    let files: Vec<ExportedFile> = collect_sharded_jsonl_with_limits(
        &entries,
        "data/files",
        limits,
        &mut staging_acc,
        limits.max_files,
    )?;
    let reactions: Vec<ExportedReaction> = collect_sharded_jsonl_with_limits(
        &entries,
        "data/reactions",
        limits,
        &mut staging_acc,
        limits.max_messages.saturating_mul(4),
    )?;
    let pins: Vec<ExportedPin> = collect_sharded_jsonl_with_limits(
        &entries,
        "data/pins",
        limits,
        &mut staging_acc,
        limits.max_messages,
    )?;

    let mut rx_by_msg: HashMap<uuid::Uuid, Vec<NormalizedReaction>> = HashMap::new();
    for r in reactions {
        let emoji = truncate_utf8_bytes(&r.emoji, MAX_EMOJI_SHORTCODE_BYTES).to_string();
        if emoji.is_empty() {
            continue;
        }
        let entry = rx_by_msg.entry(r.message_id).or_default();
        if entry.len() >= MAX_REACTIONS_PER_MESSAGE {
            continue;
        }
        entry.push(NormalizedReaction {
            user_source_id: r.user_id.to_string(),
            emoji,
            created_at: r.created_at,
        });
    }
    let mut pin_by_msg: HashMap<uuid::Uuid, uuid::Uuid> = HashMap::new();
    for p in pins {
        pin_by_msg.insert(p.message_id, p.pinned_by);
    }

    let oar_instance = manifest
        .workspace_id
        .map(|id| id.to_string())
        .or_else(|| manifest.workspace_slug.clone())
        .unwrap_or_default();
    let mut archive = NormalizedArchive {
        source: "oarchat".into(),
        encrypted,
        ..Default::default()
    };
    let mut retained_acc = limits.new_retained_accountant();
    if !oar_instance.is_empty() {
        archive.set_source_instance_id_budgeted(oar_instance, &mut retained_acc)?;
    }

    for u in users {
        archive.push_user_budgeted(
            NormalizedUser {
                source_id: u.id.to_string(),
                username: u
                    .email
                    .split('@')
                    .next()
                    .unwrap_or(&u.display_name)
                    .to_string(),
                display_name: u.display_name,
                email: Some(u.email),
                title: u.title,
                role: u.role,
                deactivated: u.deactivated,
                is_member: u.is_member,
            },
            limits,
            &mut retained_acc,
        )?;
    }

    for c in channels {
        archive.push_channel_budgeted(
            NormalizedChannel {
                source_id: c.id.to_string(),
                team_name: None,
                name: c.name,
                topic: c.topic,
                kind: c.kind,
                visibility_verified: true,
                category_name: None,
                archived: false,
                creator_source_id: Some(c.created_by.to_string()),
                member_source_ids: c.member_ids.into_iter().map(|i| i.to_string()).collect(),
                dm_key: c.dm_key,
                created_at: c.created_at,
            },
            limits,
            &mut retained_acc,
        )?;
    }

    // Exclude replies whose thread root was deleted or omitted from the OarChat archive (M23),
    // along with any attachment files referenced exclusively by those skipped orphan replies.
    let mut sorted_oar_msgs = messages;
    sorted_oar_msgs.sort_by_key(|m| (m.parent_id.is_some(), m.seq));
    let mut valid_oar_msg_ch: HashMap<uuid::Uuid, uuid::Uuid> = HashMap::new();
    let mut kept_oar_messages = Vec::with_capacity(sorted_oar_msgs.len());
    let mut kept_oar_file_ids: HashSet<uuid::Uuid> = HashSet::new();
    let mut skipped_orphan_file_ids: HashSet<uuid::Uuid> = HashSet::new();
    let collect_oar_files = |body: &Value, dst: &mut HashSet<uuid::Uuid>| {
        if let Some(arr) = body.get("attachments").and_then(Value::as_array) {
            for att in arr {
                if let Some(fid) = att
                    .get("file_id")
                    .and_then(Value::as_str)
                    .and_then(|s| uuid::Uuid::parse_str(s).ok())
                {
                    dst.insert(fid);
                }
            }
        }
    };
    for m in sorted_oar_msgs {
        if let Some(pid) = m.parent_id
            && valid_oar_msg_ch.get(&pid) != Some(&m.channel_id)
        {
            collect_oar_files(&m.body, &mut skipped_orphan_file_ids);
            continue;
        }
        valid_oar_msg_ch.insert(m.id, m.channel_id);
        collect_oar_files(&m.body, &mut kept_oar_file_ids);
        kept_oar_messages.push(m);
    }
    let orphan_only_oar_files: HashSet<uuid::Uuid> = skipped_orphan_file_ids
        .difference(&kept_oar_file_ids)
        .copied()
        .collect();

    let mut seen_oar_files: HashSet<uuid::Uuid> = HashSet::new();
    for f in files {
        if orphan_only_oar_files.contains(&f.id) || !seen_oar_files.insert(f.id) {
            continue;
        }
        let blob = f
            .archived_path
            .as_deref()
            .and_then(|p| entries.get(p))
            .cloned();
        archive.push_file_budgeted(
            NormalizedFile {
                source_id: f.id.to_string(),
                uploader_source_id: Some(f.uploader_id.to_string()),
                name: f.name,
                mime: f.mime,
                size: blob.as_ref().map(|b| b.len() as i64).unwrap_or(f.size),
                bytes: blob,
                remote_url: None,
                created_at: f.created_at,
            },
            limits,
            &mut retained_acc,
        )?;
    }

    for m in kept_oar_messages {
        let text = m
            .body
            .get("text")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let mention_all = m
            .body
            .get("mention_all")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let mention_ids = m
            .body
            .get("mention_user_ids")
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(Value::as_str)
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default();
        let att_refs = m
            .body
            .get("attachments")
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(|it| {
                        let fid = it.get("file_id").and_then(Value::as_str)?;
                        let name = it
                            .get("name")
                            .and_then(Value::as_str)
                            .unwrap_or("attachment");
                        Some(NormalizedAttachmentRef {
                            file_source_id: fid.to_string(),
                            name: name.to_string(),
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();
        let mut extra_map = serde_json::Map::new();
        for key in ["blocks", "reply_to", "sender_name"] {
            if let Some(val) = m.body.get(key)
                && !val.is_null()
            {
                extra_map.insert(key.to_string(), val.clone());
            }
        }
        if let Some(sys_src) = m.body.get("system_source").and_then(Value::as_str)
            && matches!(sys_src, "pulse" | "beacon" | "issues")
        {
            extra_map.insert(
                "system_source".to_string(),
                Value::String(sys_src.to_string()),
            );
        }
        if let Some(icon_raw) = m.body.get("icon_emoji").and_then(Value::as_str) {
            let clean_icon = crate::analytics::scoring::truncate_clean_text(icon_raw, 32);
            if !clean_icon.is_empty() {
                extra_map.insert("icon_emoji".to_string(), Value::String(clean_icon));
            }
        }
        if let Some(card_val) = m.body.get("analytics_card")
            && let Ok(mut card) =
                serde_json::from_value::<oarchat_protocol::AnalyticsCardDto>(card_val.clone())
        {
            let clean_opt = |o: Option<String>, max: usize| {
                o.map(|s| crate::analytics::scoring::truncate_clean_text(&s, max))
                    .filter(|s| !s.is_empty())
            };
            if card.redacted {
                card = oarchat_protocol::AnalyticsCardDto::redacted_placeholder();
            } else {
                card.site_id = clean_opt(card.site_id, 64);
                card.site_name = clean_opt(card.site_name, 80);
                card.card_kind = match card.card_kind.as_str() {
                    "alert" | "ai_report" | "visitor_evidence" | "snapshot" => card.card_kind,
                    _ => "snapshot".to_string(),
                };
                card.title = crate::analytics::scoring::truncate_clean_text(&card.title, 160);
                card.badge = clean_opt(card.badge, 40);
                card.summary = crate::analytics::scoring::truncate_clean_text(&card.summary, 400);
                card.visitor_id = clean_opt(card.visitor_id, 64);
                card.target_section = clean_opt(card.target_section, 32);
                card.period = clean_opt(card.period, 16);
                let clean_pct =
                    |v: Option<f64>| v.filter(|x| x.is_finite()).map(|x| x.clamp(0.0, 100.0));
                let clean_count = |v: Option<i64>| v.filter(|&n| n >= 0);
                card.uv = clean_count(card.uv);
                card.clean_pv = clean_count(card.clean_pv);
                card.pv = clean_count(card.pv);
                card.online_now = clean_count(card.online_now);
                card.dc_count = clean_count(card.dc_count);
                card.fake_search_count = clean_count(card.fake_search_count);
                card.clean_ratio_pct = clean_pct(card.clean_ratio_pct);
                card.risk_ratio_pct = clean_pct(card.risk_ratio_pct);
                card.bounce_pct = clean_pct(card.bounce_pct);
            }
            if let Ok(clean_card_val) = serde_json::to_value(card) {
                extra_map.insert("analytics_card".to_string(), clean_card_val);
            }
        }
        if let Some(card_val) = m.body.get("monitor_card")
            && let Ok(mut card) =
                serde_json::from_value::<oarchat_protocol::MonitorCardDto>(card_val.clone())
        {
            let clean_opt = |o: Option<String>, max: usize| {
                o.map(|s| crate::analytics::scoring::truncate_clean_text(&s, max))
                    .filter(|s| !s.is_empty())
            };
            let clean_f64 = |v: Option<f64>| v.filter(|x| x.is_finite());
            if card.redacted {
                card = oarchat_protocol::MonitorCardDto::redacted_placeholder();
            } else {
                card.node_id = clean_opt(card.node_id, 64);
                card.node_name = clean_opt(card.node_name, 80);
                card.region = clean_opt(card.region, 64);
                card.card_kind = match card.card_kind.as_str() {
                    "alert" | "snapshot" | "fleet_summary" => card.card_kind,
                    _ => "snapshot".to_string(),
                };
                card.severity = match card.severity.as_str() {
                    "crit" | "warn" | "info" | "ok" => card.severity,
                    _ => "info".to_string(),
                };
                card.title = crate::analytics::scoring::truncate_clean_text(&card.title, 160);
                card.badge = clean_opt(card.badge, 40);
                card.summary = crate::analytics::scoring::truncate_clean_text(&card.summary, 400);
                let clean_pct =
                    |v: Option<f64>| v.filter(|x| x.is_finite()).map(|x| x.clamp(0.0, 100.0));
                card.cpu_pct = clean_pct(card.cpu_pct);
                card.ram_pct = clean_pct(card.ram_pct);
                card.disk_pct = clean_pct(card.disk_pct);
                card.net_in_mbps = clean_f64(card.net_in_mbps).filter(|&v| v >= 0.0);
                card.group_key = card
                    .group_key
                    .as_deref()
                    .map(str::trim)
                    .and_then(|g| match g {
                        "prod" | "db" | "edge" | "other" => Some(g.to_string()),
                        _ => None,
                    });
                card.incident_id = clean_opt(card.incident_id, 64);
                card.target_tab = card
                    .target_tab
                    .as_deref()
                    .map(str::trim)
                    .and_then(|t| match t {
                        "fleet" | "node" | "alerts" => Some(t.to_string()),
                        _ => None,
                    });
            }
            if let Ok(clean_card_val) = serde_json::to_value(card) {
                extra_map.insert("monitor_card".to_string(), clean_card_val);
            }
        }
        if let Some(card_val) = m.body.get("issue_card")
            && let Ok(mut card) =
                serde_json::from_value::<oarchat_protocol::IssueCardDto>(card_val.clone())
        {
            let clean_opt = |o: Option<String>, max: usize| {
                o.map(|s| crate::analytics::scoring::truncate_clean_text(&s, max))
                    .filter(|s| !s.is_empty())
            };
            if card.redacted {
                card = oarchat_protocol::IssueCardDto::redacted_placeholder();
            } else {
                card.issue_key =
                    crate::analytics::scoring::truncate_clean_text(&card.issue_key, 24);
                card.title = crate::analytics::scoring::truncate_clean_text(&card.title, 200);
                card.status =
                    if oarchat_protocol::ALL_ISSUE_STATUSES.contains(&card.status.as_str()) {
                        card.status
                    } else {
                        oarchat_protocol::ISSUE_STATUS_TODO.to_string()
                    };
                card.priority =
                    if oarchat_protocol::ALL_ISSUE_PRIORITIES.contains(&card.priority.as_str()) {
                        card.priority
                    } else {
                        oarchat_protocol::ISSUE_PRIORITY_MEDIUM.to_string()
                    };
                card.assignee_name = clean_opt(card.assignee_name, 120);
                card.channel_name = clean_opt(card.channel_name, 80);
                card.cycle_name = clean_opt(card.cycle_name, 80);
                card.pr_ref = clean_opt(card.pr_ref, 120);
                card.source_type =
                    card.source_type
                        .as_deref()
                        .map(str::trim)
                        .and_then(|s| match s {
                            "chat" | "beacon" | "support" | "github" => Some(s.to_string()),
                            _ => None,
                        });
                card.subtask_total = card.subtask_total.min(50);
                card.subtask_done = card.subtask_done.min(card.subtask_total);
            }
            if let Ok(clean_card_val) = serde_json::to_value(card) {
                extra_map.insert("issue_card".to_string(), clean_card_val);
            }
        }
        let pinned_by = pin_by_msg.get(&m.id).copied();
        archive.push_message_budgeted(
            NormalizedMessage {
                source_id: m.id.to_string(),
                channel_source_id: m.channel_id.to_string(),
                parent_source_id: m.parent_id.map(|p| p.to_string()),
                sender_source_id: m.sender_id.to_string(),
                text,
                mention_source_user_ids: mention_ids,
                mention_all,
                attachments: att_refs,
                reactions: rx_by_msg.remove(&m.id).unwrap_or_default(),
                pinned: pinned_by.is_some(),
                pinned_by_source_id: pinned_by.map(|u| u.to_string()),
                extra_body: (!extra_map.is_empty()).then_some(extra_map),
                created_at: m.created_at,
                edited_at: m.edited_at,
            },
            limits,
            &mut retained_acc,
        )?;
    }
    drop(staging_acc);
    drop(entries);

    archive.finish_budget(retained_acc, mem_guards)
}

#[cfg(test)]
mod review_regression_tests {
    use super::*;

    fn build_stored_zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let mut out = Vec::new();
        let mut cd = Vec::new();
        for (name, data) in entries {
            let off = out.len() as u32;
            let crc = crc32fast::hash(data);
            let nb = name.as_bytes();
            out.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
            out.extend_from_slice(&20u16.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&crc.to_le_bytes());
            out.extend_from_slice(&(data.len() as u32).to_le_bytes());
            out.extend_from_slice(&(data.len() as u32).to_le_bytes());
            out.extend_from_slice(&(nb.len() as u16).to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(nb);
            out.extend_from_slice(data);

            cd.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
            cd.extend_from_slice(&20u16.to_le_bytes());
            cd.extend_from_slice(&20u16.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&crc.to_le_bytes());
            cd.extend_from_slice(&(data.len() as u32).to_le_bytes());
            cd.extend_from_slice(&(data.len() as u32).to_le_bytes());
            cd.extend_from_slice(&(nb.len() as u16).to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&0u32.to_le_bytes());
            cd.extend_from_slice(&off.to_le_bytes());
            cd.extend_from_slice(nb);
        }
        let cd_off = out.len() as u32;
        let cd_sz = cd.len() as u32;
        out.extend_from_slice(&cd);
        out.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
        out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
        out.extend_from_slice(&cd_sz.to_le_bytes());
        out.extend_from_slice(&cd_off.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out
    }

    #[test]
    fn r2_rocketchat_deduplicates_shared_file_source_id() {
        let zip = build_stored_zip(&[
            (
                "channels.json",
                br#"[{"_id":"R1","name":"general","t":"c"}]"#,
            ),
            (
                "messages.json",
                br#"[
                    {"_id":"M1","rid":"R1","msg":"first","u":{"_id":"U1","username":"alice"},"file":{"_id":"F_SHARED","name":"doc.txt","type":"text/plain"}},
                    {"_id":"M2","rid":"R1","msg":"second","u":{"_id":"U1","username":"alice"},"file":{"_id":"F_SHARED","name":"doc.txt","type":"text/plain"}}
                ]"#,
            ),
            ("uploads/F_SHARED", b"hello shared file"),
        ]);
        let arch = parse_rocketchat_zip(&zip).expect("parse rocketchat zip");
        assert_eq!(arch.messages.len(), 2);
        assert_eq!(
            arch.files.len(),
            1,
            "R2: duplicate file._id across messages must be deduplicated in archive.files"
        );
    }

    #[test]
    fn r13_slack_skips_nested_attachment_json_files() {
        let zip = build_stored_zip(&[
            (
                "channels.json",
                br#"[{"id":"C1","name":"general","is_channel":true}]"#,
            ),
            (
                "general/2026-01-01.json",
                br#"[{"type":"message","ts":"1700000000.000100","user":"U1","text":"hi"}]"#,
            ),
            (
                "general/attachments/meta.json",
                br#"{"not":"a message array"}"#,
            ),
        ]);
        let arch = parse_slack_zip(&zip).expect("parse slack zip");
        assert_eq!(arch.messages.len(), 1);
        assert!(
            !arch
                .warnings
                .iter()
                .any(|w| w.contains("attachments/meta.json")),
            "R13: nested <channel>/attachments/*.json must be skipped cleanly without warnings"
        );
    }

    #[test]
    fn r14_zip64_huge_offset_returns_err_instead_of_panicking() {
        // Craft minimal buffer with ZIP64 EOCD Locator pointing to u64::MAX - 10 + EOCD with 0xFFFF_FFFF.
        let mut buf = vec![0u8; 64];
        let loc = 64 - 22 - 20;
        buf[loc..loc + 4].copy_from_slice(&0x0706_4b50u32.to_le_bytes());
        buf[loc + 8..loc + 16].copy_from_slice(&(u64::MAX - 10).to_le_bytes());
        let eocd = 64 - 22;
        buf[eocd..eocd + 4].copy_from_slice(&0x0605_4b50u32.to_le_bytes());
        buf[eocd + 10..eocd + 12].copy_from_slice(&0xFFFFu16.to_le_bytes());
        buf[eocd + 12..eocd + 16].copy_from_slice(&0xFFFF_FFFFu32.to_le_bytes());
        buf[eocd + 16..eocd + 20].copy_from_slice(&0xFFFF_FFFFu32.to_le_bytes());
        assert!(
            read_zip_safe(&buf).is_err(),
            "R14: huge ZIP64 offset must return Err cleanly without debug overflow panic"
        );
    }

    #[test]
    fn online_limits_enforce_decompression_memory_budget_and_ratio() {
        use flate2::{Compression, write::DeflateEncoder};
        use std::io::Write as _;

        // Build a valid deflated ZIP containing 2 MiB of zeros (compresses to ~2 KiB -> ~1000x ratio).
        let raw_payload = vec![0u8; 2 * 1024 * 1024];
        let mut enc = DeflateEncoder::new(Vec::new(), Compression::best());
        enc.write_all(&raw_payload).unwrap();
        let compressed = enc.finish().unwrap();
        assert!(compressed.len() < 8192);

        let crc = crc32fast::hash(&raw_payload);
        let name = b"big.json";
        let mut zip = Vec::new();
        // Local file header (method 8 = deflate)
        zip.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
        zip.extend_from_slice(&20u16.to_le_bytes());
        zip.extend_from_slice(&0u16.to_le_bytes());
        zip.extend_from_slice(&8u16.to_le_bytes());
        zip.extend_from_slice(&0u16.to_le_bytes());
        zip.extend_from_slice(&0u16.to_le_bytes());
        zip.extend_from_slice(&crc.to_le_bytes());
        zip.extend_from_slice(&(compressed.len() as u32).to_le_bytes());
        zip.extend_from_slice(&(raw_payload.len() as u32).to_le_bytes());
        zip.extend_from_slice(&(name.len() as u16).to_le_bytes());
        zip.extend_from_slice(&0u16.to_le_bytes());
        zip.extend_from_slice(name);
        zip.extend_from_slice(&compressed);

        let cd_offset = zip.len() as u32;
        zip.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
        zip.extend_from_slice(&20u16.to_le_bytes());
        zip.extend_from_slice(&20u16.to_le_bytes());
        zip.extend_from_slice(&0u16.to_le_bytes());
        zip.extend_from_slice(&8u16.to_le_bytes());
        zip.extend_from_slice(&0u16.to_le_bytes());
        zip.extend_from_slice(&0u16.to_le_bytes());
        zip.extend_from_slice(&crc.to_le_bytes());
        zip.extend_from_slice(&(compressed.len() as u32).to_le_bytes());
        zip.extend_from_slice(&(raw_payload.len() as u32).to_le_bytes());
        zip.extend_from_slice(&(name.len() as u16).to_le_bytes());
        zip.extend_from_slice(&0u16.to_le_bytes());
        zip.extend_from_slice(&0u16.to_le_bytes());
        zip.extend_from_slice(&0u16.to_le_bytes());
        zip.extend_from_slice(&0u16.to_le_bytes());
        zip.extend_from_slice(&0u32.to_le_bytes());
        zip.extend_from_slice(&0u32.to_le_bytes());
        zip.extend_from_slice(name);

        let cd_size = (zip.len() as u32) - cd_offset;
        zip.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
        zip.extend_from_slice(&0u16.to_le_bytes());
        zip.extend_from_slice(&0u16.to_le_bytes());
        zip.extend_from_slice(&1u16.to_le_bytes());
        zip.extend_from_slice(&1u16.to_le_bytes());
        zip.extend_from_slice(&cd_size.to_le_bytes());
        zip.extend_from_slice(&cd_offset.to_le_bytes());
        zip.extend_from_slice(&0u16.to_le_bytes());

        // 1. Tight process SpoolBudget (128 KiB) must reject decompression amplification immediately
        //    and release all reserved bytes on error.
        let budget = Arc::new(crate::state::SpoolBudget::new(128 * 1024));
        let mut limits = ArchiveReadLimits::online(budget.clone());
        limits.max_compression_ratio = 10_000; // isolate budget check
        let err = read_zip_safe_with_limits(&zip, &limits)
            .err()
            .expect("must reject ZIP exceeding decompressed SpoolBudget");
        assert!(
            err.to_string().contains("import_memory_budget_exceeded"),
            "unexpected error: {err}"
        );
        assert_eq!(
            budget.used_bytes(),
            0,
            "failed decompression must release memory budget"
        );

        // 2. Default online ratio cap (25x) must reject high-ratio ZIP bombs even with large budget.
        let large_budget = Arc::new(crate::state::SpoolBudget::new(64 * 1024 * 1024));
        let online_limits = ArchiveReadLimits::online(large_budget.clone());
        assert!(
            read_zip_safe_with_limits(&zip, &online_limits).is_err(),
            "online limits must reject high-compression ZIP bomb"
        );
        assert_eq!(large_budget.used_bytes(), 0);
    }

    #[test]
    fn encrypted_oarchat_and_json_ast_enforce_memory_budget_before_allocating() {
        // 1. Encrypted OARENC1 payload must check plaintext length & reserve memory budget BEFORE decrypting.
        let raw_plain = vec![b'X'; 256 * 1024];
        let enc = crate::exports::encrypt_archive(&raw_plain, "SecretPass#2026").unwrap();
        assert_eq!(
            crate::exports::encrypted_archive_plaintext_len(&enc).unwrap(),
            raw_plain.len()
        );

        let tight_budget = Arc::new(crate::state::SpoolBudget::new(64 * 1024));
        let limits_budget = ArchiveReadLimits::online(tight_budget.clone());
        let err_budget =
            parse_oarchat_archive_with_limits(&enc, Some("SecretPass#2026"), false, &limits_budget)
                .expect_err("encrypted archive exceeding SpoolBudget must fail before decryption");
        assert!(
            err_budget
                .to_string()
                .contains("import_memory_budget_exceeded"),
            "unexpected error: {err_budget}"
        );
        assert_eq!(tight_budget.used_bytes(), 0);

        let limits_cap = ArchiveReadLimits {
            max_total_uncompressed_bytes: 64 * 1024,
            ..Default::default()
        };
        let err_cap = parse_oarchat_archive_with_limits(
            &enc,
            Some("SecretPass#2026"),
            false,
            &limits_cap,
        )
        .expect_err(
            "encrypted archive exceeding max_total_uncompressed_bytes must fail before decryption",
        );
        assert!(
            err_cap.to_string().contains("archive_bomb_detected"),
            "unexpected error: {err_cap}"
        );

        // 2. Tiny-element JSON DOM amplification (`[0,0,0,...]` / `[{},{},...]`):
        //    A 32 KiB JSON array of 16,000 tiny 2-byte elements (`0,`) expands to ~768 KiB of
        //    `serde_json::Value` DOM (~24x raw size — far above any naive 4x multiplier!).
        //    Even with a 256 KiB budget (8x raw size), live per-node accounting aborts mid-parse.
        let mut tiny_elems = String::with_capacity(34 * 1024);
        tiny_elems.push('[');
        for i in 0..16_000 {
            if i > 0 {
                tiny_elems.push(',');
            }
            tiny_elems.push('0');
        }
        tiny_elems.push(']');
        assert!(tiny_elems.len() < 34 * 1024);

        let tiny_zip = build_stored_zip(&[
            (
                "channels.json",
                br#"[{"id":"C1","name":"general","is_channel":true}]"#,
            ),
            ("general/2026-01-01.json", tiny_elems.as_bytes()),
        ]);
        let dom_budget = Arc::new(crate::state::SpoolBudget::new(256 * 1024));
        let dom_limits = ArchiveReadLimits::online(dom_budget.clone());
        let err_dom = parse_slack_zip_with_limits(&tiny_zip, &dom_limits)
            .expect_err("tiny-element 24x JSON DOM amplification must be rejected live");
        assert!(
            err_dom
                .to_string()
                .contains("import_memory_budget_exceeded"),
            "unexpected error: {err_dom}"
        );
        assert_eq!(dom_budget.used_bytes(), 0);

        // 3. Deeply nested JSON bomb (`[[[...]]]`) is rejected immediately by nesting guard.
        let deep_json = format!("{}{}", "[".repeat(80), "]".repeat(80));
        let deep_limits =
            ArchiveReadLimits::online(Arc::new(crate::state::SpoolBudget::new(4 * 1024 * 1024)));
        let err_deep = deep_limits
            .parse_json_value_budgeted(deep_json.as_bytes(), "deep.json")
            .err()
            .expect("deeply nested JSON must be rejected");
        assert!(
            err_deep.to_string().contains("archive_bomb_detected"),
            "unexpected error: {err_deep}"
        );

        // 4. Multi-file cumulative `NormalizedArchive.messages` accounting + retained lifetime guards:
        //    40 small daily Slack files (~2.5 KiB each, 30 messages/file = 1,200 messages total).
        //    Each single file's temporary JSON DOM is tiny (< 40 KiB) and freed after parsing that file,
        //    but accumulated `archive.messages` (~450+ KiB) MUST still be charged live AND remain
        //    reserved in `SpoolBudget` for the entire lifetime of `NormalizedArchive` until dropped!
        let mut owned_files: Vec<(String, Vec<u8>)> = Vec::new();
        owned_files.push((
            "channels.json".to_string(),
            br#"[{"id":"C1","name":"general","is_channel":true}]"#.to_vec(),
        ));
        for day in 1..=40 {
            let mut arr = String::from("[");
            for seq in 0..30 {
                if seq > 0 {
                    arr.push(',');
                }
                let ts = 1_735_689_600 + day * 100 + seq;
                arr.push_str(&format!(
                    r#"{{"type":"message","ts":"{ts}.000100","user":"U1","text":"m{day}-{seq}"}}"#
                ));
            }
            arr.push(']');
            owned_files.push((format!("general/2026-01-{day:02}.json"), arr.into_bytes()));
        }
        let zip_refs: Vec<(&str, &[u8])> = owned_files
            .iter()
            .map(|(k, v)| (k.as_str(), v.as_slice()))
            .collect();
        let multi_file_zip = build_stored_zip(&zip_refs);

        // 4a. Budget fits raw ZIP (~100 KiB) + any single file DOM (~40 KiB), but NOT 1,200 retained messages!
        let accum_tight = Arc::new(crate::state::SpoolBudget::new(300 * 1024));
        let accum_tight_limits = ArchiveReadLimits::online(accum_tight.clone());
        let err_accum = parse_slack_zip_with_limits(&multi_file_zip, &accum_tight_limits)
            .expect_err("cumulative NormalizedArchive.messages across files must respect budget");
        assert!(
            err_accum
                .to_string()
                .contains("import_memory_budget_exceeded"),
            "unexpected error: {err_accum}"
        );
        assert_eq!(accum_tight.used_bytes(), 0);

        // 4b. With sufficient budget, parse succeeds AND `NormalizedArchive` holds its retained
        //     memory reservation AFTER per-file DOMs and raw ZIP entries drop, releasing on drop(arch).
        let accum_ok = Arc::new(crate::state::SpoolBudget::new(4 * 1024 * 1024));
        let accum_ok_limits = ArchiveReadLimits::online(accum_ok.clone());
        let arch = parse_slack_zip_with_limits(&multi_file_zip, &accum_ok_limits)
            .expect("multi-file Slack archive should parse within 4 MiB budget");
        assert_eq!(arch.messages.len(), 1200);
        let retained_while_alive = accum_ok.used_bytes();
        assert!(
            retained_while_alive >= 250 * 1024,
            "NormalizedArchive must retain its SpoolBudget reservation while alive (got {retained_while_alive} bytes)"
        );
        drop(arch);
        assert_eq!(
            accum_ok.used_bytes(),
            0,
            "dropping NormalizedArchive must release 100% of its SpoolBudget reservation"
        );

        // 5. Rocket.Chat CSV tiny-cell amplification (`,`, repeated 16,000 times = 16 KiB raw -> 768 KiB Vec<String>)
        //    must be rejected live by `parse_csv_rows_budgeted` without OOM!
        let csv_bomb = format!("username,ts,msg\n{}", ",".repeat(16_000));
        let csv_zip = build_stored_zip(&[
            (
                "channels.csv",
                b"name,creator,type,members\ngeneral,alice,public,alice\n",
            ),
            ("general.csv", csv_bomb.as_bytes()),
        ]);
        let csv_budget = Arc::new(crate::state::SpoolBudget::new(256 * 1024));
        let csv_limits = ArchiveReadLimits::online(csv_budget.clone());
        let err_csv = parse_rocketchat_zip_with_limits(&csv_zip, &csv_limits)
            .expect_err("CSV cell amplification exceeding budget must be rejected live");
        assert!(
            err_csv
                .to_string()
                .contains("import_memory_budget_exceeded"),
            "unexpected error: {err_csv}"
        );
        assert_eq!(csv_budget.used_bytes(), 0);
    }

    #[test]
    fn fixed_online_limits_use_permanent_error_prefix_not_transient_budget() {
        // Record-count cap: large SpoolBudget so only the fixed online cap can trip.
        let mut arr = String::from("[");
        for seq in 0..3 {
            if seq > 0 {
                arr.push(',');
            }
            arr.push_str(&format!(
                r#"{{"type":"message","ts":"1735689600.00010{seq}","user":"U1","text":"m{seq}"}}"#
            ));
        }
        arr.push(']');
        let zip = build_stored_zip(&[
            (
                "channels.json",
                br#"[{"id":"C1","name":"general","is_channel":true}]"#,
            ),
            ("general/2026-01-01.json", arr.as_bytes()),
        ]);
        let budget = Arc::new(crate::state::SpoolBudget::new(64 * 1024 * 1024));
        let mut limits = ArchiveReadLimits::online(budget.clone());
        limits.max_messages = 2;
        let err = parse_slack_zip_with_limits(&zip, &limits)
            .expect_err("message count over the online cap must be rejected");
        let msg = err.to_string();
        assert!(is_online_limit_err_msg(&msg), "unexpected error: {msg}");
        assert!(!msg.contains("import_memory_budget_exceeded"), "{msg}");
        assert!(is_fatal_parse_limit_err(&err));
        assert_eq!(budget.used_bytes(), 0);

        // Retained-bytes cap on the accountant is also a fixed (permanent) limit.
        let mut acc = MemoryAccountant::new(Some(budget.clone()), 1024);
        let err = acc.charge(4096).expect_err("retained cap must trip");
        assert!(is_online_limit_err_msg(&err.to_string()), "{err}");
        drop(acc);

        // True process-wide budget contention stays the transient budget error.
        let tight = Arc::new(crate::state::SpoolBudget::new(4096));
        let mut acc = MemoryAccountant::new(Some(tight), u64::MAX);
        let err = acc
            .charge(64 * 1024)
            .and_then(|_| acc.flush())
            .expect_err("budget contention must trip");
        assert!(
            err.to_string().contains("import_memory_budget_exceeded"),
            "{err}"
        );
        assert!(!is_online_limit_err_msg(&err.to_string()));
    }

    #[test]
    fn mattermost_team_filter_excludes_other_teams_from_membership_limits_and_budget() {
        let mut lines = vec![
            r#"{"type":"team","team":{"name":"target-team","display_name":"Target"}}"#.to_string(),
            r#"{"type":"team","team":{"name":"excluded-team","display_name":"Excluded"}}"#
                .to_string(),
            r#"{"type":"channel","channel":{"team":"target-team","name":"general","type":"O"}}"#
                .to_string(),
        ];
        // User belongs to 1 channel in `target-team` and 10 channels in `excluded-team`
        // via nested `user.teams[].channels[]`, plus 10 standalone `channel_member` rows in `excluded-team`.
        let excluded_user_channels: Vec<String> = (0..10)
            .map(|i| format!(r#"{{"name":"ex-user-ch-{i}"}}"#))
            .collect();
        lines.push(format!(
            r#"{{"type":"user","user":{{"username":"alice","email":"alice@example.com","teams":[{{"name":"target-team","channels":[{{"name":"general"}}]}},{{"name":"excluded-team","channels":[{}]}}]}}}}"#,
            excluded_user_channels.join(",")
        ));
        for i in 0..10 {
            lines.push(format!(
                r#"{{"type":"channel_member","channel_member":{{"team":"excluded-team","channel":"ex-cm-ch-{i}","user":"alice"}}}}"#
            ));
        }
        lines.push(
            r#"{"type":"post","post":{"team":"target-team","channel":"general","user":"alice","message":"hello","create_at":1735689600000}}"#
                .to_string(),
        );
        let jsonl = lines.join("\n");
        let zip = build_stored_zip(&[("import.jsonl", jsonl.as_bytes())]);

        // Set `max_channels = 2` (so `max_member_channels = 4`), which 20 excluded-team channels
        // would immediately exceed if `team_filter` did not filter memberships before accounting.
        let budget = Arc::new(crate::state::SpoolBudget::new(4 * 1024 * 1024));
        let mut limits = ArchiveReadLimits::online(budget.clone());
        limits.max_channels = 2;
        limits.max_retained_bytes = 64 * 1024;

        let filtered = parse_mattermost_zip_with_limits(&zip, Some("target-team"), &limits)
            .expect("excluded team memberships must not trip online limits or retained budget");
        assert_eq!(filtered.channels.len(), 1);
        assert_eq!(filtered.channels[0].source_id, "target-team/general");
        assert_eq!(filtered.channels[0].member_source_ids, vec!["alice"]);
        assert_eq!(filtered.messages.len(), 1);
        let retained_bytes = budget.used_bytes();
        assert!(
            retained_bytes < 16 * 1024,
            "retained memory should only cover target team (got {retained_bytes} bytes)"
        );
        drop(filtered);
        assert_eq!(budget.used_bytes(), 0);

        // Without `team_filter`, the same archive exceeds `max_member_channels = 4`.
        let err = parse_mattermost_zip_with_limits(&zip, None, &limits)
            .expect_err("unfiltered parse must enforce membership channel limit");
        assert!(is_online_limit_err_msg(&err.to_string()), "{err}");
        assert_eq!(budget.used_bytes(), 0);
    }

    #[test]
    fn oarchat_parser_sanitizes_and_preserves_monitor_card_with_redaction_enforcement() {
        use flate2::Compression;
        use flate2::write::GzEncoder;
        use std::io::Write;

        fn build_tar_gz(entries: &[(&str, &[u8])]) -> Vec<u8> {
            let mut tar = Vec::new();
            for (name, data) in entries {
                let mut hdr = [0u8; 512];
                let nb = name.as_bytes();
                hdr[..nb.len()].copy_from_slice(nb);
                hdr[100..108].copy_from_slice(b"0000644\0");
                hdr[108..116].copy_from_slice(b"0000000\0");
                hdr[116..124].copy_from_slice(b"0000000\0");
                let sz = format!("{:011o}\0", data.len());
                hdr[124..136].copy_from_slice(sz.as_bytes());
                hdr[136..148].copy_from_slice(b"00000000000\0");
                hdr[148..156].fill(b' ');
                hdr[156] = b'0';
                hdr[257..263].copy_from_slice(b"ustar\0");
                hdr[263..265].copy_from_slice(b"00");
                let cksum: u32 = hdr.iter().map(|&b| u32::from(b)).sum();
                let ck_str = format!("{cksum:06o}\0 ");
                hdr[148..156].copy_from_slice(ck_str.as_bytes());
                tar.extend_from_slice(&hdr);
                tar.extend_from_slice(data);
                let rem = data.len() % 512;
                if rem != 0 {
                    tar.resize(tar.len() + (512 - rem), 0);
                }
            }
            tar.resize(tar.len() + 1024, 0);
            let mut gz = GzEncoder::new(Vec::new(), Compression::default());
            gz.write_all(&tar).unwrap();
            gz.finish().unwrap()
        }

        let ws_id = uuid::Uuid::new_v4();
        let uid = uuid::Uuid::new_v4();
        let cid = uuid::Uuid::new_v4();
        let m1 = uuid::Uuid::new_v4();
        let m2 = uuid::Uuid::new_v4();
        let ts = "2026-12-28T00:00:00Z";

        let users = format!(
            r#"{{"id":"{uid}","email":"alice@example.com","display_name":"Alice","role":"owner","is_member":true,"deactivated":false,"created_at":"{ts}"}}"#
        );
        let channels = format!(
            r#"{{"id":"{cid}","name":"ops","topic":"","kind":"public","created_by":"{uid}","created_at":"{ts}","member_ids":["{uid}"]}}"#
        );
        let long_title = format!("{}\x07", "T".repeat(250));
        let long_summary = format!("{}\x00", "S".repeat(600));
        let msg_normal = serde_json::json!({
            "id": m1,
            "channel_id": cid,
            "sender_id": uuid::Uuid::nil(),
            "sender_name": "OarChat Beacon",
            "seq": 1,
            "body": {
                "text": "",
                "system_source": "beacon",
                "icon_emoji": "🛰️",
                "monitor_card": {
                    "redacted": false,
                    "node_id": "node-123",
                    "node_name": "prod-eu-01\u{0000}",
                    "region": "eu-west-1",
                    "card_kind": "unknown_kind",
                    "severity": "bogus_sev",
                    "title": long_title,
                    "badge": "B".repeat(80),
                    "summary": long_summary,
                    "cpu_pct": 188.5,
                    "ram_pct": -5.0,
                    "net_in_mbps": -12.0,
                    "incident_id": "inc-42",
                    "target_tab": "invalid_tab"
                },
                "analytics_card": {
                    "redacted": false,
                    "site_id": "site-1",
                    "card_kind": "snapshot",
                    "title": "Pulse Snapshot",
                    "summary": "ok",
                    "uv": -999,
                    "clean_pv": 42,
                    "pv": -1,
                    "online_now": 3,
                    "clean_ratio_pct": 145.5,
                    "risk_ratio_pct": -2.0,
                    "bounce_pct": 55.2,
                    "dc_count": -7,
                    "fake_search_count": 4
                }
            },
            "created_at": ts
        });
        let msg_redacted = serde_json::json!({
            "id": m2,
            "channel_id": cid,
            "sender_id": uid,
            "sender_name": "OarChat Beacon",
            "seq": 2,
            "body": {
                "text": "",
                "system_source": "spoofed_unknown",
                "icon_emoji": "   ",
                "monitor_card": {
                    "redacted": true,
                    "node_id": "secret-node",
                    "node_name": "secret-host",
                    "card_kind": "alert",
                    "severity": "crit",
                    "title": "Secret outage",
                    "summary": "Sensitive IP 10.0.0.1"
                }
            },
            "created_at": ts
        });
        let messages = format!("{msg_normal}\n{msg_redacted}\n");
        let manifest = serde_json::json!({
            "schema_version": 1,
            "exported_at": ts,
            "scope": "workspace_migration",
            "workspace_id": ws_id,
            "workspace_name": "BeaconWS",
            "workspace_slug": "beacon-ws",
            "message_count": 2,
            "channel_count": 1,
            "file_count": 0,
            "consented_dm_users": 0,
            "file_checksums": {}
        });

        let raw = build_tar_gz(&[
            ("manifest.json", manifest.to_string().as_bytes()),
            ("data/users.jsonl", users.as_bytes()),
            ("data/channels.jsonl", channels.as_bytes()),
            ("data/messages.jsonl", messages.as_bytes()),
            ("data/files.jsonl", b""),
            ("data/reactions.jsonl", b""),
            ("data/pins.jsonl", b""),
        ]);

        let parsed = parse_oarchat_archive(&raw, None, false).expect("parse oarchat archive");
        assert_eq!(parsed.messages.len(), 2);

        let extra1 = parsed.messages[0]
            .extra_body
            .as_ref()
            .expect("extra_body for normal card");
        assert_eq!(
            extra1.get("system_source").and_then(|v| v.as_str()),
            Some("beacon")
        );
        assert_eq!(
            extra1.get("icon_emoji").and_then(|v| v.as_str()),
            Some("🛰️")
        );
        let card1: oarchat_protocol::MonitorCardDto = serde_json::from_value(
            extra1
                .get("monitor_card")
                .expect("monitor_card preserved")
                .clone(),
        )
        .unwrap();
        assert!(!card1.redacted);
        assert_eq!(card1.node_name.as_deref(), Some("prod-eu-01"));
        assert_eq!(card1.card_kind, "snapshot");
        assert_eq!(card1.severity, "info");
        assert_eq!(card1.title.chars().count(), 160);
        assert_eq!(card1.badge.as_deref().map(|s| s.chars().count()), Some(40));
        assert_eq!(card1.summary.chars().count(), 400);
        assert_eq!(card1.cpu_pct, Some(100.0));
        assert_eq!(card1.ram_pct, Some(0.0));
        assert_eq!(card1.net_in_mbps, None);
        assert_eq!(card1.target_tab, None);
        let an1: oarchat_protocol::AnalyticsCardDto = serde_json::from_value(
            extra1
                .get("analytics_card")
                .expect("analytics_card preserved")
                .clone(),
        )
        .unwrap();
        assert_eq!(an1.uv, None);
        assert_eq!(an1.clean_pv, Some(42));
        assert_eq!(an1.pv, None);
        assert_eq!(an1.online_now, Some(3));
        assert_eq!(an1.dc_count, None);
        assert_eq!(an1.fake_search_count, Some(4));
        assert_eq!(an1.clean_ratio_pct, Some(100.0));
        assert_eq!(an1.risk_ratio_pct, Some(0.0));
        assert_eq!(an1.bounce_pct, Some(55.2));

        let extra2 = parsed.messages[1]
            .extra_body
            .as_ref()
            .expect("extra_body for redacted card");
        assert!(extra2.get("system_source").is_none());
        assert!(extra2.get("icon_emoji").is_none());
        let card2: oarchat_protocol::MonitorCardDto = serde_json::from_value(
            extra2
                .get("monitor_card")
                .expect("redacted monitor_card preserved")
                .clone(),
        )
        .unwrap();
        assert_eq!(
            card2,
            oarchat_protocol::MonitorCardDto::redacted_placeholder()
        );
    }
}
