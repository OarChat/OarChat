use crate::audit;
use crate::db;
use crate::error::{ApiError, ApiResult};
use crate::files::FileStorageLocation;
use crate::models::AuditLogDto;
use crate::state::AppState;
use anyhow::{Context, Result, bail, ensure};
use chrono::{DateTime, Duration as ChronoDuration, Utc};
use flate2::Compression;
use flate2::read::GzDecoder;
use flate2::write::{DeflateEncoder, GzEncoder};
use oarchat_protocol::exports::{
    CreateChannelExportRequest, CreatePersonalExportRequest, CreateWorkspaceExportRequest,
    CreatedSiemTokenDto, ExportConsentRemindResponse, ExportDownloadUrlResponse, ExportJobDto,
    PersonalExportsResponse, SiemTokenDto, WorkspaceExportConsentSummaryDto,
    WorkspaceExportsResponse,
};
use rand::RngCore;
use ring::aead::{AES_256_GCM, Aad, LessSafeKey, Nonce, UnboundKey};
use ring::pbkdf2;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::{PgPool, Row};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::{Read, Write};
use std::num::NonZeroU32;
use std::path::Path;
use uuid::Uuid;

pub const EXPORT_ARCHIVE_TTL_HOURS: i64 = 24;
pub const EXPORT_DOWNLOAD_URL_TTL_SECS: u64 = 15 * 60;
pub const PERSONAL_EXPORT_COOLDOWN_HOURS: i64 = 24;
pub const MAX_EXPORT_ARCHIVE_BYTES: usize = 512 * 1024 * 1024;
pub const EXPORT_MAX_SINGLE_ENTRY_BYTES: usize = 128 * 1024 * 1024;
pub const EXPORT_JSONL_SHARD_BYTES: usize = 32 * 1024 * 1024;
pub const MAX_INLINE_ATTACHMENT_BYTES: i64 = 250 * 1024 * 1024;
const OARENC_MAGIC: &[u8; 8] = b"OARENC1\0";
const OARENC_PBKDF2_ITERS: u32 = 100_000;
const OARENC_HEADER_LEN: usize = 8 + 4 + 16 + 12;

fn bad_req(code: &'static str, msg: impl Into<String>) -> ApiError {
    ApiError::bad_request(code, msg)
}

fn sha256_hex(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

pub fn export_object_key(job_id: Uuid) -> String {
    format!("exp-{}", job_id.simple())
}

// ============================================================================
// Pure-Rust Archive Builders & Readers (POSIX USTAR .tar.gz + Deflate .zip + AES-256-GCM)
// ============================================================================

pub fn is_encrypted_archive(data: &[u8]) -> bool {
    data.len() >= OARENC_HEADER_LEN && &data[..8] == OARENC_MAGIC
}

pub fn encrypt_archive(plaintext: &[u8], passphrase: &str) -> Result<Vec<u8>> {
    ensure!(!passphrase.is_empty(), "passphrase must not be empty");
    let mut salt = [0u8; 16];
    let mut nonce_bytes = [0u8; 12];
    rand::rngs::OsRng.fill_bytes(&mut salt);
    rand::rngs::OsRng.fill_bytes(&mut nonce_bytes);
    let mut key_bytes = [0u8; 32];
    pbkdf2::derive(
        pbkdf2::PBKDF2_HMAC_SHA256,
        NonZeroU32::new(OARENC_PBKDF2_ITERS).unwrap(),
        &salt,
        passphrase.as_bytes(),
        &mut key_bytes,
    );
    let mut header = Vec::with_capacity(OARENC_HEADER_LEN);
    header.extend_from_slice(OARENC_MAGIC);
    header.extend_from_slice(&OARENC_PBKDF2_ITERS.to_be_bytes());
    header.extend_from_slice(&salt);
    header.extend_from_slice(&nonce_bytes);

    let key = LessSafeKey::new(
        UnboundKey::new(&AES_256_GCM, &key_bytes).map_err(|_| anyhow::anyhow!("aead key init"))?,
    );
    let mut out = Vec::with_capacity(OARENC_HEADER_LEN + plaintext.len() + AES_256_GCM.tag_len());
    out.extend_from_slice(&header);
    out.extend_from_slice(plaintext);
    let tag = key
        .seal_in_place_separate_tag(
            Nonce::assume_unique_for_key(nonce_bytes),
            Aad::from(header.as_slice()),
            &mut out[OARENC_HEADER_LEN..],
        )
        .map_err(|_| anyhow::anyhow!("aead seal failed"))?;
    out.extend_from_slice(tag.as_ref());
    Ok(out)
}

/// Exact plaintext byte length of an `OARENC1` AES-256-GCM ciphertext without allocating.
pub fn encrypted_archive_plaintext_len(ciphertext: &[u8]) -> Result<usize> {
    ensure!(
        is_encrypted_archive(ciphertext),
        "archive does not have OARENC1 header"
    );
    ciphertext
        .len()
        .checked_sub(OARENC_HEADER_LEN + 16)
        .ok_or_else(|| anyhow::anyhow!("truncated OARENC1 ciphertext"))
}

pub fn decrypt_archive(ciphertext: &[u8], passphrase: &str) -> Result<Vec<u8>> {
    decrypt_archive_with_limit(ciphertext, passphrase, usize::MAX)
}

pub fn decrypt_archive_with_limit(
    ciphertext: &[u8],
    passphrase: &str,
    max_plaintext_bytes: usize,
) -> Result<Vec<u8>> {
    let expected_plain_len = encrypted_archive_plaintext_len(ciphertext)?;
    ensure!(
        expected_plain_len <= max_plaintext_bytes,
        "archive_bomb_detected: encrypted archive plaintext ({expected_plain_len} bytes) exceeds limit ({max_plaintext_bytes} bytes)"
    );
    ensure!(
        !passphrase.is_empty(),
        "archive is encrypted; provide --passphrase"
    );
    let iters = u32::from_be_bytes(ciphertext[8..12].try_into().unwrap());
    ensure!(
        (10_000..=2_000_000).contains(&iters),
        "unsupported PBKDF2 iteration count: {iters}"
    );
    let salt = &ciphertext[12..28];
    let nonce_bytes: [u8; 12] = ciphertext[28..40].try_into().unwrap();
    let header = &ciphertext[..OARENC_HEADER_LEN];
    let mut key_bytes = [0u8; 32];
    pbkdf2::derive(
        pbkdf2::PBKDF2_HMAC_SHA256,
        NonZeroU32::new(iters).unwrap(),
        salt,
        passphrase.as_bytes(),
        &mut key_bytes,
    );
    let key = LessSafeKey::new(
        UnboundKey::new(&AES_256_GCM, &key_bytes).map_err(|_| anyhow::anyhow!("aead key init"))?,
    );
    // Decrypt in-place and truncate off the 16-byte AEAD tag so plaintext is never duplicated.
    let mut buf = ciphertext[OARENC_HEADER_LEN..].to_vec();
    let plain_len = key
        .open_in_place(
            Nonce::assume_unique_for_key(nonce_bytes),
            Aad::from(header),
            &mut buf,
        )
        .map_err(|_| anyhow::anyhow!("decryption failed (wrong passphrase or corrupted archive)"))?
        .len();
    buf.truncate(plain_len);
    Ok(buf)
}

fn validate_archive_entry_path(raw: &str) -> Result<String> {
    let p = raw.trim().replace('\\', "/");
    ensure!(
        !p.is_empty() && !p.starts_with('/') && !p.contains('\0') && p.len() <= 240,
        "invalid archive entry path: `{raw}`"
    );
    for seg in p.split('/') {
        ensure!(
            !seg.is_empty() && seg != "." && seg != "..",
            "unsafe archive entry path segment in `{raw}`"
        );
    }
    Ok(p)
}

/// Minimal POSIX USTAR tar.gz writer (supports paths up to 240 bytes via ustar prefix)
/// with strict uncompressed total and per-entry limits matching both CLI and online restore.
pub struct TarGzWriter {
    gz: GzEncoder<Vec<u8>>,
    uncompressed_bytes: usize,
}

impl TarGzWriter {
    pub fn new() -> Self {
        Self {
            gz: GzEncoder::new(Vec::new(), Compression::default()),
            uncompressed_bytes: 0,
        }
    }

    pub fn add_bytes(&mut self, path: &str, data: &[u8]) -> Result<()> {
        let clean = validate_archive_entry_path(path)?;
        ensure!(
            data.len() <= EXPORT_MAX_SINGLE_ENTRY_BYTES,
            "archive entry `{clean}` exceeds single-entry restore limit ({} bytes)",
            EXPORT_MAX_SINGLE_ENTRY_BYTES
        );
        let padded = (data.len() + 511) & !511;
        let next_uncompressed = self
            .uncompressed_bytes
            .checked_add(512)
            .and_then(|v| v.checked_add(padded))
            .context("tar uncompressed size overflow")?;
        ensure!(
            next_uncompressed.saturating_add(1024) <= MAX_EXPORT_ARCHIVE_BYTES,
            "export archive uncompressed size exceeds 512 MiB restore ceiling; narrow date range or exclude large attachments"
        );
        let (prefix, name) = if clean.len() <= 100 {
            ("", clean.as_str())
        } else if let Some(idx) = clean.rfind('/') {
            let (p, n) = (&clean[..idx], &clean[idx + 1..]);
            ensure!(
                p.len() <= 155 && n.len() <= 100,
                "tar path exceeds ustar limits: `{clean}`"
            );
            (p, n)
        } else {
            bail!("tar filename exceeds 100 bytes: `{clean}`");
        };

        let mut hdr = [0u8; 512];
        hdr[..name.len()].copy_from_slice(name.as_bytes());
        hdr[100..108].copy_from_slice(b"0000644\0");
        hdr[108..116].copy_from_slice(b"0000000\0");
        hdr[116..124].copy_from_slice(b"0000000\0");
        let size_oct = format!("{:011o}\0", data.len());
        hdr[124..136].copy_from_slice(size_oct.as_bytes());
        let mtime = Utc::now().timestamp().max(0) as u64;
        let mtime_oct = format!("{mtime:011o}\0");
        hdr[136..148].copy_from_slice(mtime_oct.as_bytes());
        hdr[148..156].fill(b' ');
        hdr[156] = b'0';
        hdr[257..263].copy_from_slice(b"ustar\0");
        hdr[263..265].copy_from_slice(b"00");
        if !prefix.is_empty() {
            hdr[345..345 + prefix.len()].copy_from_slice(prefix.as_bytes());
        }
        let cksum: u32 = hdr.iter().map(|&b| u32::from(b)).sum();
        let ck_str = format!("{cksum:06o}\0 ");
        hdr[148..156].copy_from_slice(ck_str.as_bytes());

        self.gz.write_all(&hdr)?;
        self.gz.write_all(data)?;
        let rem = data.len() % 512;
        if rem != 0 {
            let pad = [0u8; 512];
            self.gz.write_all(&pad[..512 - rem])?;
        }
        self.uncompressed_bytes = next_uncompressed;
        Ok(())
    }

    pub fn finish(mut self) -> Result<Vec<u8>> {
        self.gz.write_all(&[0u8; 1024])?;
        Ok(self.gz.finish()?)
    }
}

impl Default for TarGzWriter {
    fn default() -> Self {
        Self::new()
    }
}

pub fn parse_tar_gz(bytes: &[u8]) -> Result<BTreeMap<String, Vec<u8>>> {
    let mut dec = GzDecoder::new(bytes);
    let mut raw = Vec::new();
    dec.by_ref()
        .take((MAX_EXPORT_ARCHIVE_BYTES + 1) as u64)
        .read_to_end(&mut raw)?;
    ensure!(
        raw.len() <= MAX_EXPORT_ARCHIVE_BYTES,
        "archive exceeds maximum supported size"
    );
    let mut out = BTreeMap::new();
    let mut off = 0usize;
    while off + 512 <= raw.len() {
        let hdr = &raw[off..off + 512];
        if hdr.iter().all(|&b| b == 0) {
            break;
        }
        let stored_ck = std::str::from_utf8(&hdr[148..156])
            .ok()
            .and_then(|s| u32::from_str_radix(s.trim_matches(['\0', ' ']), 8).ok())
            .context("invalid tar header checksum")?;
        let calc_ck: u32 = hdr
            .iter()
            .enumerate()
            .map(|(i, &b)| {
                if (148..156).contains(&i) {
                    u32::from(b' ')
                } else {
                    u32::from(b)
                }
            })
            .sum();
        ensure!(stored_ck == calc_ck, "corrupted tar header checksum");

        fn read_cstr(slice: &[u8]) -> Result<&str> {
            let end = slice.iter().position(|&b| b == 0).unwrap_or(slice.len());
            Ok(std::str::from_utf8(&slice[..end])?)
        }
        let name = read_cstr(&hdr[..100])?;
        let prefix = read_cstr(&hdr[345..500])?;
        let full = if prefix.is_empty() {
            name.to_string()
        } else {
            format!("{prefix}/{name}")
        };
        let clean = validate_archive_entry_path(&full)?;
        let size_s = read_cstr(&hdr[124..136])?.trim();
        let size = usize::from_str_radix(size_s, 8).context("invalid tar entry size")?;
        ensure!(
            size <= EXPORT_MAX_SINGLE_ENTRY_BYTES,
            "tar entry `{clean}` exceeds single-entry restore limit"
        );
        off += 512;
        ensure!(off + size <= raw.len(), "truncated tar entry `{clean}`");
        out.insert(clean, raw[off..off + size].to_vec());
        let pad = (512 - (size % 512)) % 512;
        off += size + pad;
    }
    Ok(out)
}

/// Pure-Rust Deflate ZIP archive writer with UTF-8 filenames (`0x0800` flag).
pub struct ZipWriter {
    buf: Vec<u8>,
    entries: Vec<ZipCentralEntry>,
    uncompressed_bytes: usize,
}

struct ZipCentralEntry {
    name: Vec<u8>,
    crc: u32,
    comp_len: u32,
    raw_len: u32,
    method: u16,
    local_offset: u32,
}

impl ZipWriter {
    pub fn new() -> Self {
        Self {
            buf: Vec::new(),
            entries: Vec::new(),
            uncompressed_bytes: 0,
        }
    }

    pub fn add_bytes(&mut self, path: &str, data: &[u8]) -> Result<()> {
        let clean = validate_archive_entry_path(path)?;
        ensure!(
            data.len() <= EXPORT_MAX_SINGLE_ENTRY_BYTES,
            "zip entry `{clean}` exceeds single-entry restore limit ({} bytes)",
            EXPORT_MAX_SINGLE_ENTRY_BYTES
        );
        let next_uncompressed = self
            .uncompressed_bytes
            .checked_add(data.len())
            .context("zip uncompressed size overflow")?;
        ensure!(
            next_uncompressed <= MAX_EXPORT_ARCHIVE_BYTES,
            "export zip uncompressed size exceeds 512 MiB ceiling; narrow date range or exclude large attachments"
        );
        self.uncompressed_bytes = next_uncompressed;
        let name = clean.into_bytes();
        let crc = crc32fast::hash(data);
        let mut enc = DeflateEncoder::new(Vec::new(), Compression::default());
        enc.write_all(data)?;
        let deflated = enc.finish()?;
        let (method, payload): (u16, &[u8]) = if deflated.len() < data.len() {
            (8, &deflated)
        } else {
            (0, data)
        };
        let local_offset = u32::try_from(self.buf.len()).context("zip exceeds 4GB limit")?;
        let comp_len = u32::try_from(payload.len()).context("zip entry exceeds 4GB")?;
        let raw_len = u32::try_from(data.len()).context("zip entry exceeds 4GB")?;
        let name_len = u16::try_from(name.len()).context("zip filename too long")?;

        // Local file header
        self.buf.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
        self.buf.extend_from_slice(&20u16.to_le_bytes()); // version needed
        self.buf.extend_from_slice(&0x0800u16.to_le_bytes()); // UTF-8
        self.buf.extend_from_slice(&method.to_le_bytes());
        self.buf.extend_from_slice(&0u16.to_le_bytes()); // mod time
        self.buf.extend_from_slice(&0x5821u16.to_le_bytes()); // mod date
        self.buf.extend_from_slice(&crc.to_le_bytes());
        self.buf.extend_from_slice(&comp_len.to_le_bytes());
        self.buf.extend_from_slice(&raw_len.to_le_bytes());
        self.buf.extend_from_slice(&name_len.to_le_bytes());
        self.buf.extend_from_slice(&0u16.to_le_bytes()); // extra len
        self.buf.extend_from_slice(&name);
        self.buf.extend_from_slice(payload);

        self.entries.push(ZipCentralEntry {
            name,
            crc,
            comp_len,
            raw_len,
            method,
            local_offset,
        });
        Ok(())
    }

    pub fn finish(mut self) -> Result<Vec<u8>> {
        let cd_offset = u32::try_from(self.buf.len()).context("zip exceeds 4GB limit")?;
        for e in &self.entries {
            let name_len = u16::try_from(e.name.len()).context("zip filename too long")?;
            self.buf.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
            self.buf.extend_from_slice(&20u16.to_le_bytes()); // version made by
            self.buf.extend_from_slice(&20u16.to_le_bytes()); // version needed
            self.buf.extend_from_slice(&0x0800u16.to_le_bytes()); // UTF-8
            self.buf.extend_from_slice(&e.method.to_le_bytes());
            self.buf.extend_from_slice(&0u16.to_le_bytes());
            self.buf.extend_from_slice(&0x5821u16.to_le_bytes());
            self.buf.extend_from_slice(&e.crc.to_le_bytes());
            self.buf.extend_from_slice(&e.comp_len.to_le_bytes());
            self.buf.extend_from_slice(&e.raw_len.to_le_bytes());
            self.buf.extend_from_slice(&name_len.to_le_bytes());
            self.buf.extend_from_slice(&0u16.to_le_bytes()); // extra
            self.buf.extend_from_slice(&0u16.to_le_bytes()); // comment
            self.buf.extend_from_slice(&0u16.to_le_bytes()); // disk
            self.buf.extend_from_slice(&0u16.to_le_bytes()); // int attrs
            self.buf.extend_from_slice(&0u32.to_le_bytes()); // ext attrs
            self.buf.extend_from_slice(&e.local_offset.to_le_bytes());
            self.buf.extend_from_slice(&e.name);
        }
        let cd_size = u32::try_from(self.buf.len()).unwrap() - cd_offset;
        let count = u16::try_from(self.entries.len()).context("too many zip entries")?;
        // EOCD
        self.buf.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
        self.buf.extend_from_slice(&0u16.to_le_bytes());
        self.buf.extend_from_slice(&0u16.to_le_bytes());
        self.buf.extend_from_slice(&count.to_le_bytes());
        self.buf.extend_from_slice(&count.to_le_bytes());
        self.buf.extend_from_slice(&cd_size.to_le_bytes());
        self.buf.extend_from_slice(&cd_offset.to_le_bytes());
        self.buf.extend_from_slice(&0u16.to_le_bytes());
        Ok(self.buf)
    }
}

impl Default for ZipWriter {
    fn default() -> Self {
        Self::new()
    }
}

// ============================================================================
// Safe Formatters (Markdown, Offline Quiet Precision HTML, CSV, JSONL)
// ============================================================================

pub fn html_escape(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len() + 16);
    for ch in raw.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(ch),
        }
    }
    out
}

pub fn csv_escape_cell(raw: &str) -> String {
    let first_sig = raw.chars().find(|c| !c.is_whitespace() && !c.is_control());
    let needs_prefix = raw
        .chars()
        .next()
        .is_some_and(|c| c.is_control() || matches!(c, '=' | '+' | '-' | '@' | '\t' | '\r'))
        || first_sig.is_some_and(|c| matches!(c, '=' | '+' | '-' | '@'));
    let safe = if needs_prefix {
        format!("'{raw}")
    } else {
        raw.to_string()
    };
    let needs_quote = safe.contains([',', '"', '\n', '\r']);
    if !needs_quote {
        return safe;
    }
    let mut out = String::with_capacity(safe.len() + 4);
    out.push('"');
    for ch in safe.chars() {
        if ch == '"' {
            out.push_str("\"\"");
        } else {
            out.push(ch);
        }
    }
    out.push('"');
    out
}

pub fn format_audit_logs_csv(logs: &[AuditLogDto]) -> String {
    let mut out = String::with_capacity(64 + logs.len().saturating_mul(128));
    out.push_str("id,created_at,actor_id,actor_name,action,target_type,target_id,ip,meta\n");
    for log in logs {
        let meta_s = serde_json::to_string(&log.meta).unwrap_or_else(|_| "{}".into());
        let id_s = log.id.to_string();
        let ts_s = log.created_at.to_rfc3339();
        let aid_s = log.actor_id.map(|u| u.to_string()).unwrap_or_default();
        let cells = [
            id_s.as_str(),
            ts_s.as_str(),
            aid_s.as_str(),
            log.actor_name.as_deref().unwrap_or(""),
            log.action.as_str(),
            log.target_type.as_str(),
            log.target_id.as_str(),
            log.ip.as_deref().unwrap_or(""),
            meta_s.as_str(),
        ];
        for (idx, cell) in cells.into_iter().enumerate() {
            if idx > 0 {
                out.push(',');
            }
            out.push_str(&csv_escape_cell(cell));
        }
        out.push('\n');
    }
    out
}

pub fn format_audit_logs_jsonl(logs: &[AuditLogDto]) -> String {
    let mut out = String::with_capacity(logs.len().saturating_mul(192));
    for log in logs {
        if let Ok(line) = serde_json::to_string(log) {
            out.push_str(&line);
            out.push('\n');
        }
    }
    out
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExportedMessage {
    pub id: Uuid,
    pub channel_id: Uuid,
    pub parent_id: Option<Uuid>,
    pub sender_id: Uuid,
    pub sender_name: String,
    pub seq: i64,
    pub body: Value,
    pub created_at: DateTime<Utc>,
    pub edited_at: Option<DateTime<Utc>>,
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExportedChannel {
    pub id: Uuid,
    pub name: String,
    pub topic: String,
    pub kind: String,
    pub created_by: Uuid,
    pub created_at: DateTime<Utc>,
    pub dm_key: Option<String>,
    #[serde(default)]
    pub member_ids: Vec<Uuid>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExportedUser {
    pub id: Uuid,
    pub email: String,
    pub display_name: String,
    pub title: Option<String>,
    pub role: String,
    pub deactivated: bool,
    pub created_at: DateTime<Utc>,
    #[serde(default = "default_true")]
    pub is_member: bool,
    #[serde(default)]
    pub deactivated_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExportedReaction {
    pub message_id: Uuid,
    pub user_id: Uuid,
    pub emoji: String,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExportedPin {
    pub channel_id: Uuid,
    pub message_id: Uuid,
    pub pinned_by: Uuid,
    pub pinned_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExportedFile {
    pub id: Uuid,
    pub uploader_id: Uuid,
    pub name: String,
    pub mime: String,
    pub size: i64,
    pub checksum: String,
    pub created_at: DateTime<Utc>,
    pub archived_path: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExportManifest {
    pub schema_version: u32,
    pub exported_at: DateTime<Utc>,
    pub scope: String,
    pub workspace_id: Option<Uuid>,
    pub workspace_name: Option<String>,
    pub workspace_slug: Option<String>,
    pub message_count: usize,
    pub channel_count: usize,
    pub file_count: usize,
    pub consented_dm_users: i64,
    pub file_checksums: BTreeMap<String, String>,
}

fn message_text(body: &Value) -> String {
    body.get("text")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string()
}

pub fn render_channel_markdown(
    channel_name: &str,
    topic: &str,
    messages: &[ExportedMessage],
) -> String {
    let mut out = String::with_capacity(512 + messages.len().saturating_mul(160));
    out.push_str(&format!("# #{channel_name}\n\n"));
    if !topic.trim().is_empty() {
        out.push_str(&format!("> {}\n\n", topic.trim()));
    }
    out.push_str(&format!(
        "_Exported from OarChat · {} messages_\n\n",
        messages.len()
    ));
    let mut last_day = String::new();
    for m in messages {
        let day = m.created_at.format("%Y-%m-%d").to_string();
        if day != last_day {
            out.push_str(&format!("## {day}\n\n"));
            last_day = day;
        }
        let hm = m.created_at.format("%H:%M").to_string();
        let edited = if m.edited_at.is_some() {
            " _(edited)_"
        } else {
            ""
        };
        let txt = message_text(&m.body);
        if m.parent_id.is_some() {
            out.push_str(&format!(
                "  > **{}** `{hm}`{edited}: {}\n\n",
                m.sender_name,
                txt.replace('\n', "\n  > ")
            ));
        } else {
            out.push_str(&format!(
                "**{}** `{hm}`{edited}\n\n{txt}\n\n",
                m.sender_name
            ));
        }
        if let Some(atts) = m.body.get("attachments").and_then(Value::as_array) {
            for a in atts {
                let name = a
                    .get("name")
                    .and_then(Value::as_str)
                    .unwrap_or("attachment");
                out.push_str(&format!("- Attachment: `{name}`\n"));
            }
            if !atts.is_empty() {
                out.push('\n');
            }
        }
    }
    out
}

pub fn render_channel_html(
    title: &str,
    subtitle: &str,
    messages: &[ExportedMessage],
    back_href: Option<&str>,
) -> String {
    let mut rows = String::with_capacity(messages.len().saturating_mul(256));
    let mut last_day = String::new();
    for m in messages {
        let day = m.created_at.format("%Y-%m-%d").to_string();
        if day != last_day {
            rows.push_str(&format!(
                "<div class=\"day\"><span>{}</span></div>\n",
                html_escape(&day)
            ));
            last_day = day;
        }
        let hm = m.created_at.format("%H:%M").to_string();
        let cls = if m.parent_id.is_some() {
            "msg reply"
        } else {
            "msg"
        };
        let edited = if m.edited_at.is_some() {
            "<span class=\"ed\">(edited)</span>"
        } else {
            ""
        };
        let body = html_escape(&message_text(&m.body)).replace('\n', "<br/>");
        let mut att_html = String::new();
        if let Some(atts) = m.body.get("attachments").and_then(Value::as_array) {
            for a in atts {
                let name = html_escape(a.get("name").and_then(Value::as_str).unwrap_or("file"));
                att_html.push_str(&format!("<div class=\"att\">{name}</div>"));
            }
        }
        rows.push_str(&format!(
            "<article class=\"{cls}\"><div class=\"meta\"><strong>{}</strong><time>{hm}</time>{edited}</div><div class=\"body\">{body}</div>{att_html}</article>\n",
            html_escape(&m.sender_name)
        ));
    }
    let back = back_href
        .map(|h| {
            format!(
                "<a class=\"back\" href=\"{}\">← All Channels</a>",
                html_escape(h)
            )
        })
        .unwrap_or_default();
    format!(
        r#"<!DOCTYPE html>
<html lang="en">
<head>
<meta charset="UTF-8"/>
<meta name="viewport" content="width=device-width,initial-scale=1"/>
<title>{title_esc} — OarChat Archive</title>
<style>
:root{{--bg:#F2F1ED;--sf:#FFFFFF;--sub:#F7F6F3;--ink:#141413;--ink2:#555450;--ink3:#8A8883;--ln:rgba(20,20,19,.08);--ac:#2B5B84;}}
@media(prefers-color-scheme:dark){{:root{{--bg:#0C0D0F;--sf:#131417;--sub:#1D2027;--ink:#ECEBE8;--ink2:#A6A5A0;--ink3:#74736E;--ln:rgba(255,255,255,.08);--ac:#6EA8DC;}}}}
*{{box-sizing:border-box;margin:0;padding:0}}
body{{background:var(--bg);color:var(--ink);font:15px/1.6 -apple-system,BlinkMacSystemFont,"Inter","PingFang SC",sans-serif;padding:24px 16px 64px}}
.wrap{{max-width:780px;margin:0 auto;background:var(--sf);border:1px solid var(--ln);border-radius:14px;overflow:hidden}}
header{{padding:18px 22px;border-bottom:1px solid var(--ln);display:flex;justify-content:space-between;align-items:center;gap:12px;flex-wrap:wrap}}
h1{{font-size:18px;font-weight:700}} .sub{{font-size:12.5px;color:var(--ink3);margin-top:2px}}
.back{{color:var(--ac);text-decoration:none;font-size:13px;font-weight:600}}
.search{{padding:10px 22px;border-bottom:1px solid var(--ln);background:var(--sub)}}
.search input{{width:100%;height:36px;padding:0 12px;border-radius:8px;border:1px solid var(--ln);background:var(--sf);color:var(--ink);font-size:13.5px}}
main{{padding:16px 22px;display:flex;flex-direction:column;gap:14px}}
.day{{display:flex;align-items:center;gap:12px;color:var(--ink3);font-size:12px;margin:6px 0}}
.day::before,.day::after{{content:"";flex:1;height:1px;background:var(--ln)}}
.msg{{padding:4px 0}} .msg.reply{{margin-left:20px;padding-left:12px;border-left:2px solid var(--ln)}}
.meta{{display:flex;align-items:baseline;gap:8px;margin-bottom:2px}} .meta strong{{font-size:14.5px}} .meta time,.ed{{font-size:12px;color:var(--ink3)}}
.body{{font-size:15px;line-height:1.55;word-break:break-word}}
.att{{display:inline-block;margin-top:6px;padding:4px 10px;border-radius:8px;background:var(--sub);border:1px solid var(--ln);font-size:12.5px;color:var(--ink2)}}
</style>
</head>
<body>
<div class="wrap">
<header><div><h1>{title_esc}</h1><div class="sub">{sub_esc}</div></div>{back}</header>
<div class="search"><input id="q" type="search" placeholder="Filter messages offline..." oninput="for(const e of document.querySelectorAll('.msg'))e.style.display=e.textContent.toLowerCase().includes(this.value.toLowerCase())?'':'none'"/></div>
<main>{rows}</main>
</div>
</body>
</html>"#,
        title_esc = html_escape(title),
        sub_esc = html_escape(subtitle),
    )
}

pub fn render_workspace_index_html(
    workspace_name: &str,
    channels: &[(String, String, usize)],
) -> String {
    let mut items = String::new();
    for (name, href, count) in channels {
        items.push_str(&format!(
            "<a class=\"ch\" href=\"{}\"><span># {}</span><span class=\"cnt\">{} messages</span></a>\n",
            html_escape(href),
            html_escape(name),
            count
        ));
    }
    format!(
        r#"<!DOCTYPE html>
<html lang="en">
<head>
<meta charset="UTF-8"/>
<meta name="viewport" content="width=device-width,initial-scale=1"/>
<title>{ws} — OarChat Offline Archive</title>
<style>
:root{{--bg:#F2F1ED;--sf:#FFFFFF;--sub:#F7F6F3;--ink:#141413;--ink3:#8A8883;--ln:rgba(20,20,19,.08);}}
@media(prefers-color-scheme:dark){{:root{{--bg:#0C0D0F;--sf:#131417;--sub:#1D2027;--ink:#ECEBE8;--ink3:#74736E;--ln:rgba(255,255,255,.08);}}}}
*{{box-sizing:border-box;margin:0;padding:0}}
body{{background:var(--bg);color:var(--ink);font:14px/1.5 -apple-system,BlinkMacSystemFont,"Inter","PingFang SC",sans-serif;padding:32px 16px}}
.wrap{{max-width:680px;margin:0 auto;background:var(--sf);border:1px solid var(--ln);border-radius:14px;overflow:hidden}}
header{{padding:20px 22px;border-bottom:1px solid var(--ln)}}
h1{{font-size:20px;font-weight:700}} p{{font-size:12.5px;color:var(--ink3);margin-top:4px}}
.ch{{display:flex;justify-content:space-between;align-items:center;padding:13px 22px;text-decoration:none;color:var(--ink);border-bottom:1px solid var(--ln)}}
.ch:last-child{{border-bottom:none}} .ch:hover{{background:var(--sub)}}
.cnt{{font-size:12px;color:var(--ink3)}}
</style>
</head>
<body>
<div class="wrap">
<header><h1>{ws}</h1><p>OarChat Offline Archive · Select a channel to browse messages.</p></header>
{items}
</div>
</body>
</html>"#,
        ws = html_escape(workspace_name)
    )
}

fn safe_slug(raw: &str, fallback: &str) -> String {
    let s: String = raw
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '-' | '_') {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect();
    let trimmed = s.trim_matches('-');
    if trimmed.is_empty() {
        fallback.to_string()
    } else {
        trimmed.chars().take(48).collect()
    }
}

fn slack_prefixed_id(prefix: char, id: Uuid) -> String {
    let hex = id.simple().to_string();
    format!("{prefix}{}", hex[..10].to_ascii_uppercase())
}

fn format_slack_ts_micros(us: i64) -> String {
    let secs = us.div_euclid(1_000_000);
    let rem = us.rem_euclid(1_000_000);
    format!("{secs}.{rem:06}")
}

fn unicode_to_slack_emoji(emoji: &str) -> String {
    let trimmed = emoji.trim();
    match trimmed {
        "👍" => "+1".into(),
        "👎" => "-1".into(),
        "❤️" | "❤" => "heart".into(),
        "🎉" => "tada".into(),
        "🚀" => "rocket".into(),
        "👀" => "eyes".into(),
        "🔥" => "fire".into(),
        "✅" => "white_check_mark".into(),
        "💯" => "100".into(),
        "👏" => "clap".into(),
        "😄" => "smile".into(),
        "😂" => "joy".into(),
        "🤔" => "thinking_face".into(),
        "👋" => "wave".into(),
        "🙏" => "pray".into(),
        "✨" => "sparkles".into(),
        "⚠️" | "⚠" => "warning".into(),
        "⭐" => "star".into(),
        other => other.trim_matches(':').to_string(),
    }
}

/// Builds a Slack-standard workspace export ZIP (`users.json`, `channels.json`, `groups.json`,
/// optional `dms.json`, per-channel daily `<dir>/<YYYY-MM-DD>.json`, and offline attachments
/// under `<dir>/attachments/<fid>-<fname>`). 100% round-trip compatible with `parse_slack_zip`.
pub fn build_slack_export_zip(
    workspace_id: Uuid,
    users: &[ExportedUser],
    msgs_by_channel: &[(ExportedChannel, Vec<ExportedMessage>)],
    reactions: &[ExportedReaction],
    pins: &[ExportedPin],
    exported_files: &[ExportedFile],
    file_blobs: &[(String, Vec<u8>)],
) -> Result<Vec<u8>> {
    let team_id = slack_prefixed_id('T', workspace_id);
    let mut zip = ZipWriter::new();

    // 1. users.json
    let mut user_id_map: HashMap<Uuid, String> = HashMap::with_capacity(users.len());
    let mut slack_users = Vec::with_capacity(users.len());
    for u in users {
        let sid = slack_prefixed_id('U', u.id);
        user_id_map.insert(u.id, sid.clone());
        let handle = safe_slug(
            u.email.split('@').next().unwrap_or(&u.display_name),
            &sid.to_ascii_lowercase(),
        );
        slack_users.push(json!({
            "id": sid,
            "team_id": team_id,
            "name": handle,
            "real_name": u.display_name,
            "deleted": u.deactivated,
            "is_owner": u.role == "owner",
            "is_admin": matches!(u.role.as_str(), "owner" | "admin"),
            "profile": {
                "display_name": u.display_name,
                "real_name": u.display_name,
                "email": u.email,
                "title": u.title.clone().unwrap_or_default(),
            }
        }));
    }
    zip.add_bytes("users.json", &serde_json::to_vec_pretty(&slack_users)?)?;

    // Index reactions, pins, files, and blobs
    let mut reactions_by_msg: HashMap<Uuid, Vec<&ExportedReaction>> = HashMap::new();
    for r in reactions {
        reactions_by_msg.entry(r.message_id).or_default().push(r);
    }
    let pinned_set: HashSet<(Uuid, Uuid)> =
        pins.iter().map(|p| (p.channel_id, p.message_id)).collect();
    let files_by_id: HashMap<Uuid, &ExportedFile> =
        exported_files.iter().map(|f| (f.id, f)).collect();
    let blobs_by_path: HashMap<&str, &[u8]> = file_blobs
        .iter()
        .map(|(p, b)| (p.as_str(), b.as_slice()))
        .collect();

    // 2. channels.json, groups.json, dms.json + per-channel daily JSON files
    let mut public_channels = Vec::new();
    let mut private_groups = Vec::new();
    let mut direct_dms = Vec::new();
    let mut used_dirs: HashSet<String> = HashSet::new();
    let mut written_attachments: HashSet<String> = HashSet::new();

    for (ch, msgs) in msgs_by_channel {
        let prefix = match ch.kind.as_str() {
            "private" => 'G',
            "direct" => 'D',
            _ => 'C',
        };
        let ch_sid = slack_prefixed_id(prefix, ch.id);
        let dir_name = if ch.kind == "direct" {
            used_dirs.insert(ch_sid.clone());
            ch_sid.clone()
        } else {
            // Preserve Unicode (e.g. CJK) channel names so Chinese channels round-trip losslessly
            // in Slack-compatible ZIP exports while capping UTF-8 byte length <= 96 bytes so
            // `{dir_name}/attachments/{file}` never exceeds the 240-byte ZIP entry path cap.
            let raw_sanitized: String = ch
                .name
                .trim()
                .chars()
                .map(|c| {
                    if c.is_control()
                        || matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|')
                        || c.is_whitespace()
                    {
                        '-'
                    } else {
                        c
                    }
                })
                .collect::<String>();
            let trimmed = raw_sanitized.trim_matches(['-', '.']);
            let mut sanitized = String::new();
            for c in trimmed.chars() {
                if sanitized.len() + c.len_utf8() > 96 {
                    break;
                }
                sanitized.push(c);
            }
            let sanitized = sanitized.trim_matches(['-', '.']).to_string();
            let base = if sanitized.is_empty() || sanitized.contains("..") {
                ch_sid.to_ascii_lowercase()
            } else {
                sanitized
            };
            if used_dirs.insert(base.clone()) {
                base
            } else {
                let mut prefix = String::new();
                for c in base.chars() {
                    if prefix.len() + c.len_utf8() > 88 {
                        break;
                    }
                    prefix.push(c);
                }
                let unique = format!("{prefix}-{}", &ch.id.simple().to_string()[..6]);
                used_dirs.insert(unique.clone());
                unique
            }
        };

        let members: Vec<String> = ch
            .member_ids
            .iter()
            .map(|uid| {
                user_id_map
                    .get(uid)
                    .cloned()
                    .unwrap_or_else(|| slack_prefixed_id('U', *uid))
            })
            .collect();
        let creator = user_id_map
            .get(&ch.created_by)
            .cloned()
            .unwrap_or_else(|| slack_prefixed_id('U', ch.created_by));
        let created_epoch = ch.created_at.timestamp().max(0);

        match ch.kind.as_str() {
            "private" => private_groups.push(json!({
                "id": ch_sid,
                "name": dir_name,
                "created": created_epoch,
                "creator": creator,
                "is_archived": false,
                "is_group": true,
                "members": members,
                "topic": { "value": ch.topic, "creator": creator, "last_set": created_epoch },
                "purpose": { "value": ch.topic, "creator": creator, "last_set": created_epoch },
            })),
            "direct" => direct_dms.push(json!({
                "id": ch_sid,
                "created": created_epoch,
                "members": members,
            })),
            _ => public_channels.push(json!({
                "id": ch_sid,
                "name": dir_name,
                "created": created_epoch,
                "creator": creator,
                "is_archived": false,
                "is_channel": true,
                "members": members,
                "topic": { "value": ch.topic, "creator": creator, "last_set": created_epoch },
                "purpose": { "value": ch.topic, "creator": creator, "last_set": created_epoch },
            })),
        }

        // Precompute strictly monotonic per-channel Slack ts and reply counts.
        let mut msg_ts_map: HashMap<Uuid, String> = HashMap::with_capacity(msgs.len());
        let mut reply_counts: HashMap<Uuid, usize> = HashMap::new();
        let mut last_us = i64::MIN;
        for m in msgs {
            let raw_us = m.created_at.timestamp_micros();
            let ts_us = if raw_us <= last_us {
                last_us + 1
            } else {
                raw_us
            };
            last_us = ts_us;
            msg_ts_map.insert(m.id, format_slack_ts_micros(ts_us));
            if let Some(pid) = m.parent_id {
                *reply_counts.entry(pid).or_insert(0) += 1;
            }
        }

        // Group messages by UTC calendar date (`YYYY-MM-DD.json`).
        let mut by_day: BTreeMap<String, Vec<Value>> = BTreeMap::new();
        for m in msgs {
            let day = m.created_at.format("%Y-%m-%d").to_string();
            let ts = msg_ts_map
                .get(&m.id)
                .cloned()
                .unwrap_or_else(|| format_slack_ts_micros(m.created_at.timestamp_micros()));
            let sender = user_id_map
                .get(&m.sender_id)
                .cloned()
                .unwrap_or_else(|| slack_prefixed_id('U', m.sender_id));
            let text = message_text(&m.body);

            let mut obj = serde_json::Map::new();
            obj.insert("type".into(), json!("message"));
            obj.insert("user".into(), json!(sender));
            obj.insert("text".into(), json!(text));
            obj.insert("ts".into(), json!(ts));

            if let Some(pid) = m.parent_id {
                if let Some(parent_ts) = msg_ts_map.get(&pid) {
                    obj.insert("thread_ts".into(), json!(parent_ts));
                }
            } else if let Some(&rc) = reply_counts.get(&m.id)
                && rc > 0
            {
                obj.insert("thread_ts".into(), json!(ts));
                obj.insert("reply_count".into(), json!(rc));
            }

            if let Some(ed) = m.edited_at {
                obj.insert(
                    "edited".into(),
                    json!({
                        "user": sender,
                        "ts": format_slack_ts_micros(ed.timestamp_micros()),
                    }),
                );
            }

            if pinned_set.contains(&(ch.id, m.id)) {
                obj.insert("pinned_to".into(), json!([ch_sid]));
            }

            if let Some(rxs) = reactions_by_msg.get(&m.id) {
                let mut grouped: Vec<(String, Vec<String>)> = Vec::new();
                for rx in rxs {
                    let ename = unicode_to_slack_emoji(&rx.emoji);
                    let u_sid = user_id_map
                        .get(&rx.user_id)
                        .cloned()
                        .unwrap_or_else(|| slack_prefixed_id('U', rx.user_id));
                    if let Some((_, users_vec)) = grouped.iter_mut().find(|(n, _)| n == &ename) {
                        if !users_vec.contains(&u_sid) {
                            users_vec.push(u_sid);
                        }
                    } else {
                        grouped.push((ename, vec![u_sid]));
                    }
                }
                if !grouped.is_empty() {
                    let rx_json: Vec<Value> = grouped
                        .into_iter()
                        .map(|(name, us)| json!({ "name": name, "count": us.len(), "users": us }))
                        .collect();
                    obj.insert("reactions".into(), Value::Array(rx_json));
                }
            }

            if let Some(atts) = m.body.get("attachments").and_then(Value::as_array) {
                let mut slack_files = Vec::new();
                for a in atts {
                    let Some(fid) = a
                        .get("file_id")
                        .and_then(Value::as_str)
                        .and_then(|s| Uuid::parse_str(s).ok())
                    else {
                        continue;
                    };
                    let f_sid = slack_prefixed_id('F', fid);
                    let (raw_name, mime, size, archived_path) =
                        if let Some(ef) = files_by_id.get(&fid) {
                            (
                                ef.name.as_str(),
                                ef.mime.as_str(),
                                ef.size,
                                ef.archived_path.as_deref(),
                            )
                        } else {
                            (
                                a.get("name")
                                    .and_then(Value::as_str)
                                    .unwrap_or("attachment"),
                                a.get("mime")
                                    .and_then(Value::as_str)
                                    .unwrap_or("application/octet-stream"),
                                a.get("size").and_then(Value::as_i64).unwrap_or(0),
                                None,
                            )
                        };
                    let safe_fname = safe_attachment_filename(fid, raw_name);
                    if let Some(ap) = archived_path
                        && let Some(blob) = blobs_by_path.get(ap)
                    {
                        let att_entry = format!("{dir_name}/attachments/{f_sid}-{safe_fname}");
                        if written_attachments.insert(att_entry.clone()) {
                            zip.add_bytes(&att_entry, blob)?;
                        }
                    }
                    slack_files.push(json!({
                        "id": f_sid,
                        "name": safe_fname,
                        "title": raw_name,
                        "mimetype": mime,
                        "size": size,
                    }));
                }
                if !slack_files.is_empty() {
                    obj.insert("files".into(), Value::Array(slack_files));
                }
            }

            by_day.entry(day).or_default().push(Value::Object(obj));
        }

        for (day, day_msgs) in by_day {
            let entry_path = format!("{dir_name}/{day}.json");
            zip.add_bytes(&entry_path, &serde_json::to_vec_pretty(&day_msgs)?)?;
        }
    }

    zip.add_bytes(
        "channels.json",
        &serde_json::to_vec_pretty(&public_channels)?,
    )?;
    zip.add_bytes("groups.json", &serde_json::to_vec_pretty(&private_groups)?)?;
    if !direct_dms.is_empty() {
        zip.add_bytes("dms.json", &serde_json::to_vec_pretty(&direct_dms)?)?;
    }

    zip.finish()
}

/// Sanitize attachment archive filename while preserving a safe ASCII extension (`{id8}_{stem}.{ext}`) (#21).
fn safe_attachment_filename(fid: Uuid, raw_name: &str) -> String {
    let id8 = &fid.simple().to_string()[..8];
    let base = raw_name
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(raw_name)
        .trim();
    if let Some((stem_raw, ext_raw)) = base.rsplit_once('.') {
        let ext: String = ext_raw
            .chars()
            .filter(|c| c.is_ascii_alphanumeric())
            .take(10)
            .collect::<String>()
            .to_ascii_lowercase();
        let stem = safe_slug(stem_raw, "file");
        if !ext.is_empty() {
            return format!("{id8}_{stem}.{ext}");
        }
    }
    let stem = safe_slug(base, &fid.simple().to_string());
    format!("{id8}_{stem}")
}

fn effective_frontend_base_url(state: &AppState) -> String {
    let snap = state.runtime.load();
    if !snap.release.app_base_url.trim().is_empty() {
        snap.release.app_base_url.clone()
    } else {
        state.app_base_url.to_string()
    }
}

// ============================================================================
// Database Queries & Consent Summary
// ============================================================================

const SQL_STRICT_DM_CONSENT: &str = "(jsonb_typeof(up.data -> 'privacy' -> 'export_dm_consent') = 'boolean' AND (up.data -> 'privacy' -> 'export_dm_consent') = 'true'::jsonb)";

pub async fn consent_summary(
    pool: &PgPool,
    workspace_id: Uuid,
    actor_id: Uuid,
) -> ApiResult<WorkspaceExportConsentSummaryDto> {
    let sql = format!(
        "SELECT
            count(*)::bigint AS total_active,
            count(*) FILTER (WHERE {SQL_STRICT_DM_CONSENT})::bigint AS consented,
            COALESCE(bool_or(m.user_id = $2 AND {SQL_STRICT_DM_CONSENT}), false) AS self_consented
         FROM memberships m
         JOIN users u ON u.id = m.user_id
         LEFT JOIN user_preferences up ON up.user_id = m.user_id
         WHERE m.workspace_id = $1 AND m.deactivated_at IS NULL AND u.deactivated_at IS NULL"
    );
    let row = sqlx::query(sqlx::AssertSqlSafe(sql))
        .bind(workspace_id)
        .bind(actor_id)
        .fetch_one(pool)
        .await?;
    Ok(WorkspaceExportConsentSummaryDto {
        total_active_members: row.get("total_active"),
        consented_members: row.get("consented"),
        self_consented: row.get("self_consented"),
    })
}

fn row_to_export_job(r: &sqlx::postgres::PgRow) -> ExportJobDto {
    ExportJobDto {
        id: r.get("id"),
        workspace_id: r.get("workspace_id"),
        channel_id: r.get("channel_id"),
        channel_name: r.get("channel_name"),
        requested_by: r.get("requested_by"),
        requester_name: r.get("requester_name"),
        scope: r.get("scope"),
        format: r.get("format"),
        status: r.get("status"),
        progress_pct: r.get("progress_pct"),
        progress_detail: r.get("progress_detail"),
        encrypted: r.get("encrypted"),
        include_attachments: r.get("include_attachments"),
        range_days: r.get("range_days"),
        max_file_bytes: r.get("max_file_bytes"),
        file_name: r.get("file_name"),
        size_bytes: r.get("size_bytes"),
        sha256: r.get("sha256"),
        message_count: r.get("message_count"),
        channel_count: r.get("channel_count"),
        file_count: r.get("file_count"),
        consented_dm_users: r.get("consented_dm_users"),
        error_message: r.get("error_message"),
        expires_at: r.get("expires_at"),
        created_at: r.get("created_at"),
        completed_at: r.get("completed_at"),
    }
}

const SQL_SELECT_EXPORT_JOB: &str = "SELECT j.id, j.workspace_id, j.channel_id, j.channel_name, j.requested_by, COALESCE(u.display_name, 'Member') AS requester_name, j.scope, j.format, j.status, j.progress_pct, j.progress_detail, j.encrypted, j.include_attachments, j.range_days, j.max_file_bytes, j.file_name, j.size_bytes, j.sha256, j.message_count, j.channel_count, j.file_count, j.consented_dm_users, j.error_message, j.expires_at, j.created_at, j.completed_at FROM data_export_jobs j LEFT JOIN users u ON u.id = j.requested_by";

pub async fn get_export_job(pool: &PgPool, job_id: Uuid) -> ApiResult<Option<ExportJobDto>> {
    let sql = format!("{SQL_SELECT_EXPORT_JOB} WHERE j.id = $1");
    let row = sqlx::query(sqlx::AssertSqlSafe(sql))
        .bind(job_id)
        .fetch_optional(pool)
        .await?;
    Ok(row.as_ref().map(row_to_export_job))
}

pub async fn list_workspace_exports(
    pool: &PgPool,
    workspace_id: Uuid,
    actor_id: Uuid,
) -> ApiResult<WorkspaceExportsResponse> {
    let role = db::workspace_role(pool, workspace_id, actor_id)
        .await?
        .ok_or(ApiError::Forbidden)?;
    if role == "guest" {
        return Err(ApiError::Forbidden);
    }
    let is_owner = role == "owner";
    let is_admin = matches!(role.as_str(), "owner" | "admin");
    let consent = consent_summary(pool, workspace_id, actor_id).await?;
    if !is_admin {
        return Ok(WorkspaceExportsResponse {
            jobs: Vec::new(),
            consent,
            siem_tokens: Vec::new(),
            can_workspace_migration: false,
            can_manage_siem: false,
        });
    }
    let sql = format!(
        "{SQL_SELECT_EXPORT_JOB} WHERE j.workspace_id = $1 AND j.scope IN ('workspace_migration', 'workspace_public') ORDER BY j.created_at DESC LIMIT 30"
    );
    let rows = sqlx::query(sqlx::AssertSqlSafe(sql))
        .bind(workspace_id)
        .fetch_all(pool)
        .await?;
    let jobs = rows.iter().map(row_to_export_job).collect();
    let siem_tokens = list_siem_tokens(pool, workspace_id).await?;
    Ok(WorkspaceExportsResponse {
        jobs,
        consent,
        siem_tokens,
        can_workspace_migration: is_owner,
        can_manage_siem: is_admin,
    })
}

pub async fn list_personal_exports(
    pool: &PgPool,
    user_id: Uuid,
) -> ApiResult<PersonalExportsResponse> {
    let sql = format!(
        "{SQL_SELECT_EXPORT_JOB} WHERE j.requested_by = $1 AND j.scope IN ('personal', 'channel') ORDER BY j.created_at DESC LIMIT 20"
    );
    let rows = sqlx::query(sqlx::AssertSqlSafe(sql))
        .bind(user_id)
        .fetch_all(pool)
        .await?;
    let jobs: Vec<ExportJobDto> = rows.iter().map(row_to_export_job).collect();
    let prefs = crate::preferences::get(pool, user_id).await?;
    let self_consented = crate::preferences::export_dm_consent(&prefs.data);
    let cutoff = Utc::now() - ChronoDuration::hours(PERSONAL_EXPORT_COOLDOWN_HOURS);
    let next_allowed_at: Option<DateTime<Utc>> = sqlx::query_scalar::<_, DateTime<Utc>>(
        "SELECT created_at FROM data_export_jobs
         WHERE requested_by = $1 AND scope = 'personal' AND created_at > $2
           AND (status IN ('queued', 'running', 'ready')
                OR (status IN ('canceled', 'expired') AND (started_at IS NOT NULL OR size_bytes IS NOT NULL)))
         ORDER BY created_at DESC LIMIT 1",
    )
    .bind(user_id)
    .bind(cutoff)
    .fetch_optional(pool)
    .await?
    .map(|dt| dt + ChronoDuration::hours(PERSONAL_EXPORT_COOLDOWN_HOURS))
    .filter(|dt| *dt > Utc::now());
    Ok(PersonalExportsResponse {
        jobs,
        self_consented,
        next_allowed_at,
    })
}

pub async fn remind_consent(
    state: &AppState,
    workspace_id: Uuid,
    actor_id: Uuid,
    ip: Option<String>,
) -> ApiResult<ExportConsentRemindResponse> {
    let pool = &state.db;
    let role = db::workspace_role(pool, workspace_id, actor_id).await?;
    if role.as_deref() != Some("owner") {
        return Err(ApiError::Forbidden);
    }
    let summary = consent_summary(pool, workspace_id, actor_id).await?;
    let max_outbox = state.runtime.load().mail.max_pending_jobs;
    let frontend_url = effective_frontend_base_url(state);

    // Serialize cooldown check, mail enqueue, and audit log insert under a single
    // workspace row lock so concurrent reminder requests cannot bypass the 24h cooldown.
    let mut tx = pool.begin().await?;
    let ws_row =
        sqlx::query("SELECT name, suspended_at FROM workspaces WHERE id = $1 FOR NO KEY UPDATE")
            .bind(workspace_id)
            .fetch_optional(&mut *tx)
            .await?
            .ok_or(ApiError::NotFound)?;
    if ws_row
        .get::<Option<DateTime<Utc>>, _>("suspended_at")
        .is_some()
    {
        return Err(ApiError::Forbidden);
    }
    let ws_name: String = ws_row.get("name");
    let recently_reminded: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM audit_logs WHERE workspace_id = $1 AND action = 'workspace.export.consent_reminded' AND created_at > now() - interval '24 hours')",
    )
    .bind(workspace_id)
    .fetch_one(&mut *tx)
    .await?;
    if recently_reminded {
        return Err(ApiError::conflict(
            "export_remind_cooldown",
            "每 24 小时仅可提醒一次未授权成员",
        ));
    }
    let pending_sql = format!(
        "SELECT m.user_id
         FROM memberships m
         JOIN users u ON u.id = m.user_id
         LEFT JOIN user_preferences up ON up.user_id = m.user_id
         WHERE m.workspace_id = $1
           AND m.deactivated_at IS NULL
           AND u.deactivated_at IS NULL
           AND u.email_verified = true
           AND NOT u.email_reset_blocked
           AND NOT COALESCE({SQL_STRICT_DM_CONSENT}, false)"
    );
    let pending_uids: Vec<Uuid> = sqlx::query_scalar(sqlx::AssertSqlSafe(pending_sql))
        .bind(workspace_id)
        .fetch_all(&mut *tx)
        .await?;
    let enqueued = crate::email_tokens::enqueue_export_notice_in_tx(
        &mut tx,
        "export_consent_reminder",
        &pending_uids,
        &frontend_url,
        json!({ "workspace_id": workspace_id, "workspace_name": ws_name }),
        max_outbox,
    )
    .await?;
    if enqueued > 0 {
        audit::record_with_executor(
            &mut *tx,
            audit::AuditEntry {
                workspace_id: Some(workspace_id),
                actor_id: Some(actor_id),
                action: "workspace.export.consent_reminded",
                target_type: "workspace",
                target_id: workspace_id.to_string(),
                meta: json!({
                    "pending_members": pending_uids.len(),
                    "enqueued_notifications": enqueued,
                    "consented_members": summary.consented_members,
                    "total_active_members": summary.total_active_members,
                }),
                ip,
            },
        )
        .await?;
    }
    tx.commit().await?;
    Ok(ExportConsentRemindResponse {
        reminded_count: enqueued,
    })
}

// ============================================================================
// Create & Execute Async Export Jobs
// ============================================================================

pub async fn create_workspace_export(
    state: AppState,
    workspace_id: Uuid,
    actor_id: Uuid,
    req: CreateWorkspaceExportRequest,
    ip: Option<String>,
) -> ApiResult<ExportJobDto> {
    let scope = req.scope.trim();
    if !matches!(scope, "workspace_migration" | "workspace_public") {
        return Err(bad_req(
            "invalid_export_scope",
            "导出模式仅支持 workspace_migration 或 workspace_public",
        ));
    }
    let role = db::workspace_role(&state.db, workspace_id, actor_id)
        .await?
        .ok_or(ApiError::Forbidden)?;
    if scope == "workspace_migration" && role != "owner" {
        return Err(ApiError::Forbidden);
    }
    if !matches!(role.as_str(), "owner" | "admin") {
        return Err(ApiError::Forbidden);
    }
    let range_days = req.range_days.map(|d| d.clamp(1, 3650));
    let max_file_bytes = req
        .max_file_bytes
        .map(|b| b.clamp(0, MAX_INLINE_ATTACHMENT_BYTES));
    let requested_format = req
        .format
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_ascii_lowercase);
    let format = match requested_format.as_deref() {
        None | Some("oarchat") => {
            if scope == "workspace_migration" {
                "oar_tar_gz"
            } else {
                "zip_html_jsonl"
            }
        }
        Some("slack_zip") => "slack_zip",
        Some(_) => {
            return Err(bad_req(
                "invalid_export_format",
                "工作区导出格式仅支持 oarchat 或 slack_zip",
            ));
        }
    };
    let passphrase = req
        .passphrase
        .map(|p| p.trim().to_string())
        .filter(|p| !p.is_empty());
    let encrypted =
        scope == "workspace_migration" && format == "oar_tar_gz" && passphrase.is_some();
    let job_id = Uuid::new_v4();
    // Serialize concurrent export creation per workspace via FOR NO KEY UPDATE (#22).
    let mut tx = state.db.begin().await?;
    let ws_suspended: Option<DateTime<Utc>> =
        sqlx::query_scalar("SELECT suspended_at FROM workspaces WHERE id = $1 FOR NO KEY UPDATE")
            .bind(workspace_id)
            .fetch_optional(&mut *tx)
            .await?
            .ok_or(ApiError::NotFound)?;
    if ws_suspended.is_some() {
        return Err(ApiError::Forbidden);
    }
    let active_jobs: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM data_export_jobs WHERE workspace_id = $1 AND status IN ('queued', 'running')",
    )
    .bind(workspace_id)
    .fetch_one(&mut *tx)
    .await?;
    if active_jobs >= 2 {
        return Err(ApiError::conflict(
            "export_in_progress",
            "当前已有正在进行的工作区导出任务，请等待完成后再试",
        ));
    }
    let (recent_ws_jobs, retained_ws_bytes): (i64, i64) = sqlx::query_as(
        "SELECT
             count(*) FILTER (
                 WHERE created_at > now() - interval '24 hours'
                   AND (status IN ('queued', 'running', 'ready')
                        OR (status IN ('canceled', 'expired')
                            AND progress_detail IS DISTINCT FROM 'consent_revoked'
                            AND (started_at IS NOT NULL OR size_bytes IS NOT NULL)))
             )::bigint,
             COALESCE(SUM(size_bytes) FILTER (WHERE status = 'ready' AND object_key IS NOT NULL), 0)::bigint
         FROM data_export_jobs
         WHERE workspace_id = $1 AND scope IN ('workspace_migration', 'workspace_public')",
    )
    .bind(workspace_id)
    .fetch_one(&mut *tx)
    .await?;
    if recent_ws_jobs >= 10 || retained_ws_bytes >= (MAX_EXPORT_ARCHIVE_BYTES as i64) * 2 {
        return Err(ApiError::conflict(
            "export_quota_exceeded",
            "24 小时内工作区导出次数或归档存储占用已达上限，请等待旧归档过期或清理后再试",
        ));
    }
    sqlx::query(
        "INSERT INTO data_export_jobs (id, workspace_id, requested_by, scope, format, status, progress_pct, progress_detail, encrypted, include_attachments, range_days, max_file_bytes)
         VALUES ($1, $2, $3, $4, $5, 'queued', 5, 'queued', $6, $7, $8, $9)",
    )
    .bind(job_id)
    .bind(workspace_id)
    .bind(actor_id)
    .bind(scope)
    .bind(format)
    .bind(encrypted)
    .bind(req.include_attachments)
    .bind(range_days)
    .bind(max_file_bytes)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;

    audit::log(
        &state.db,
        Some(workspace_id),
        Some(actor_id),
        "workspace.export.created",
        "export_job",
        job_id.to_string(),
        json!({
            "scope": scope,
            "format": format,
            "encrypted": encrypted,
            "include_attachments": req.include_attachments,
            "range_days": range_days,
        }),
        ip,
    )
    .await;

    // Enqueue real workspace-wide notice when Owner starts a full migration export (#8, #24).
    if scope == "workspace_migration" {
        let ws_name: String = sqlx::query_scalar("SELECT name FROM workspaces WHERE id = $1")
            .bind(workspace_id)
            .fetch_optional(&state.db)
            .await?
            .unwrap_or_else(|| "OarChat".into());
        let active_uids: Vec<Uuid> = sqlx::query_scalar(
            "SELECT m.user_id FROM memberships m JOIN users u ON u.id = m.user_id
             WHERE m.workspace_id = $1
               AND m.deactivated_at IS NULL
               AND u.deactivated_at IS NULL
               AND u.email_verified = true
               AND NOT u.email_reset_blocked",
        )
        .bind(workspace_id)
        .fetch_all(&state.db)
        .await?;
        let max_outbox = state.runtime.load().mail.max_pending_jobs;
        let frontend_url = effective_frontend_base_url(&state);
        let _ = crate::email_tokens::enqueue_export_notice(
            &state.db,
            "workspace_migration_notice",
            &active_uids,
            &frontend_url,
            json!({ "workspace_id": workspace_id, "workspace_name": ws_name, "job_id": job_id }),
            max_outbox,
        )
        .await;
    }

    let job = get_export_job(&state.db, job_id)
        .await?
        .ok_or(ApiError::NotFound)?;
    let runner_state = state.clone();
    tokio::spawn(async move {
        if let Err(err) = run_workspace_export_job(runner_state.clone(), job_id, passphrase).await {
            tracing::warn!(?err, %job_id, "workspace export job failed");
            let _ = mark_job_failed(&runner_state.db, job_id, &err.to_string()).await;
        }
    });
    Ok(job)
}

pub async fn create_channel_export(
    state: AppState,
    channel_id: Uuid,
    actor_id: Uuid,
    req: CreateChannelExportRequest,
    ip: Option<String>,
) -> ApiResult<ExportJobDto> {
    let format = req.format.trim();
    if !matches!(format, "markdown" | "html" | "jsonl") {
        return Err(bad_req(
            "invalid_export_format",
            "频道导出仅支持 markdown、html 或 jsonl",
        ));
    }
    // Enforce active workspace membership & non-deactivated account rules (#06).
    let workspace_id = db::channel_member_workspace(&state.db, channel_id, actor_id)
        .await?
        .ok_or(ApiError::NotChannelMember)?;
    let ch = sqlx::query("SELECT name, topic, kind FROM channels WHERE id = $1")
        .bind(channel_id)
        .fetch_optional(&state.db)
        .await?
        .ok_or(ApiError::NotFound)?;
    let ch_name: String = ch.get("name");
    let range_days = req.range_days.map(|d| d.clamp(1, 3650));
    let max_file_bytes = req
        .max_file_bytes
        .map(|b| b.clamp(0, MAX_INLINE_ATTACHMENT_BYTES));
    let job_id = Uuid::new_v4();
    {
        let mut tx = state.db.begin().await?;
        sqlx::query("SELECT id FROM users WHERE id = $1 FOR NO KEY UPDATE")
            .bind(actor_id)
            .fetch_optional(&mut *tx)
            .await?
            .ok_or(ApiError::Unauthorized)?;
        let active_ch: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM data_export_jobs WHERE requested_by = $1 AND scope = 'channel' AND status IN ('queued', 'running')",
        )
        .bind(actor_id)
        .fetch_one(&mut *tx)
        .await?;
        if active_ch >= 2 {
            return Err(ApiError::conflict(
                "export_in_progress",
                "当前已有正在进行的频道导出任务，请等待完成后再试",
            ));
        }
        let (recent_ch_jobs, retained_ch_bytes): (i64, i64) = sqlx::query_as(
            "SELECT
                 count(*) FILTER (
                     WHERE created_at > now() - interval '24 hours'
                       AND (status IN ('queued', 'running', 'ready')
                            OR (status IN ('canceled', 'expired') AND (started_at IS NOT NULL OR size_bytes IS NOT NULL)))
                 )::bigint,
                 COALESCE(SUM(size_bytes) FILTER (WHERE status = 'ready' AND object_key IS NOT NULL), 0)::bigint
             FROM data_export_jobs
             WHERE requested_by = $1 AND scope = 'channel'",
        )
        .bind(actor_id)
        .fetch_one(&mut *tx)
        .await?;
        if recent_ch_jobs >= 20 || retained_ch_bytes >= MAX_EXPORT_ARCHIVE_BYTES as i64 {
            return Err(ApiError::conflict(
                "export_quota_exceeded",
                "24 小时内频道导出次数或归档存储占用已达上限，请等待旧归档过期或取消后再试",
            ));
        }
        sqlx::query(
            "INSERT INTO data_export_jobs (id, workspace_id, channel_id, channel_name, requested_by, scope, format, status, started_at, progress_pct, progress_detail, encrypted, include_attachments, range_days, max_file_bytes)
             VALUES ($1, $2, $3, $4, $5, 'channel', $6, 'running', now(), 15, 'exporting_channel', false, $7, $8, $9)",
        )
        .bind(job_id)
        .bind(workspace_id)
        .bind(channel_id)
        .bind(&ch_name)
        .bind(actor_id)
        .bind(format)
        .bind(req.include_attachments)
        .bind(range_days)
        .bind(max_file_bytes)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
    }

    audit::log(
        &state.db,
        Some(workspace_id),
        Some(actor_id),
        "channel.export.created",
        "channel",
        channel_id.to_string(),
        json!({ "job_id": job_id, "format": format, "range_days": range_days, "channel_name": ch_name }),
        ip,
    )
    .await;

    if let Err(err) = run_channel_export_job(state.clone(), job_id).await {
        let msg = err.to_string();
        let _ = mark_job_failed(&state.db, job_id, &msg).await;
        if msg.contains("no longer has active access") {
            return Err(ApiError::NotChannelMember);
        }
        if msg.contains("memory budget") || msg.contains("export server busy") {
            return Err(ApiError::conflict(
                "export_server_busy",
                "服务器当前导出任务繁忙，请稍后再试",
            ));
        }
        if msg.contains("exceed") || msg.contains("ceiling") {
            return Err(bad_req("export_too_large", msg));
        }
        return Err(ApiError::Internal(err));
    }
    get_export_job(&state.db, job_id)
        .await?
        .ok_or(ApiError::NotFound)
}

pub async fn create_personal_export(
    state: AppState,
    actor_id: Uuid,
    req: CreatePersonalExportRequest,
    ip: Option<String>,
) -> ApiResult<ExportJobDto> {
    let format = req.format.trim();
    if !matches!(format, "zip_html_jsonl" | "markdown" | "json") {
        return Err(bad_req(
            "invalid_export_format",
            "个人数据导出仅支持 zip_html_jsonl、markdown 或 json",
        ));
    }
    let cutoff = Utc::now() - ChronoDuration::hours(PERSONAL_EXPORT_COOLDOWN_HOURS);
    let job_id = Uuid::new_v4();
    // Serialize per-user cooldown check & prevent download-then-cancel cooldown bypass (#22).
    let mut tx = state.db.begin().await?;
    sqlx::query("SELECT id FROM users WHERE id = $1 FOR NO KEY UPDATE")
        .bind(actor_id)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or(ApiError::Unauthorized)?;
    let recent: Option<DateTime<Utc>> = sqlx::query_scalar(
        "SELECT created_at FROM data_export_jobs
         WHERE requested_by = $1 AND scope = 'personal' AND created_at > $2
           AND (status IN ('queued', 'running', 'ready')
                OR (status IN ('canceled', 'expired') AND (started_at IS NOT NULL OR size_bytes IS NOT NULL)))
         ORDER BY created_at DESC LIMIT 1",
    )
    .bind(actor_id)
    .bind(cutoff)
    .fetch_optional(&mut *tx)
    .await?;
    if recent.is_some() {
        return Err(ApiError::conflict(
            "personal_export_cooldown",
            "每 24 小时仅可发起一次个人数据包导出",
        ));
    }
    sqlx::query(
        "INSERT INTO data_export_jobs (id, requested_by, scope, format, status, progress_pct, progress_detail, encrypted, include_attachments)
         VALUES ($1, $2, 'personal', $3, 'queued', 5, 'queued', false, $4)",
    )
    .bind(job_id)
    .bind(actor_id)
    .bind(format)
    .bind(req.include_attachments)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;

    audit::log(
        &state.db,
        None,
        Some(actor_id),
        "user.export_personal.created",
        "user",
        actor_id.to_string(),
        json!({
            "job_id": job_id,
            "format": format,
            "include_messages": req.include_messages,
            "include_attachments": req.include_attachments,
            "include_profile": req.include_profile,
        }),
        ip,
    )
    .await;

    let job = get_export_job(&state.db, job_id)
        .await?
        .ok_or(ApiError::NotFound)?;
    let runner_state = state.clone();
    tokio::spawn(async move {
        if let Err(err) = run_personal_export_job(
            runner_state.clone(),
            job_id,
            req.include_messages,
            req.include_profile,
        )
        .await
        {
            tracing::warn!(?err, %job_id, "personal export job failed");
            let _ = mark_job_failed(&runner_state.db, job_id, &err.to_string()).await;
        }
    });
    Ok(job)
}

async fn is_job_canceled(pool: &PgPool, job_id: Uuid) -> Result<bool> {
    let st: Option<String> =
        sqlx::query_scalar("SELECT status FROM data_export_jobs WHERE id = $1")
            .bind(job_id)
            .fetch_optional(pool)
            .await?;
    Ok(st.as_deref() == Some("canceled"))
}

async fn update_job_progress(pool: &PgPool, job_id: Uuid, pct: i32, detail: &str) -> Result<bool> {
    let res = sqlx::query(
        "UPDATE data_export_jobs SET status = 'running', started_at = COALESCE(started_at, now()), progress_pct = $2, progress_detail = $3 WHERE id = $1 AND status IN ('queued', 'running')",
    )
    .bind(job_id)
    .bind(pct.clamp(0, 99))
    .bind(detail)
    .execute(pool)
    .await?;
    Ok(res.rows_affected() > 0)
}

async fn mark_job_failed(pool: &PgPool, job_id: Uuid, err: &str) -> Result<()> {
    let msg: String = err.chars().take(400).collect();
    sqlx::query(
        "UPDATE data_export_jobs SET status = 'failed', error_message = $2, completed_at = now() WHERE id = $1 AND status IN ('queued', 'running')",
    )
    .bind(job_id)
    .bind(msg)
    .execute(pool)
    .await?;
    Ok(())
}

async fn all_dm_users_still_consented(pool: &PgPool, user_ids: &[Uuid]) -> Result<bool> {
    if user_ids.is_empty() {
        return Ok(true);
    }
    let sql = format!(
        "SELECT count(*)::bigint
         FROM users u
         LEFT JOIN user_preferences up ON up.user_id = u.id
         WHERE u.id = ANY($1)
           AND u.deactivated_at IS NULL
           AND COALESCE({SQL_STRICT_DM_CONSENT}, false)"
    );
    let ok_count: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(sql))
        .bind(user_ids)
        .fetch_one(pool)
        .await?;
    Ok(ok_count == user_ids.len() as i64)
}

async fn persist_export_archive(
    state: &AppState,
    job_id: Uuid,
    file_name: &str,
    bytes: &[u8],
    counts: (i64, i64, i64, i64),
    consented_dm_user_ids: &[Uuid],
) -> Result<()> {
    if is_job_canceled(&state.db, job_id).await? {
        return Ok(());
    }
    if !all_dm_users_still_consented(&state.db, consented_dm_user_ids).await? {
        let _ = sqlx::query(
            "UPDATE data_export_jobs
             SET status = 'canceled', progress_detail = 'consent_revoked', completed_at = COALESCE(completed_at, now())
             WHERE id = $1 AND status IN ('queued', 'running')",
        )
        .bind(job_id)
        .execute(&state.db)
        .await;
        return Ok(());
    }
    let key = export_object_key(job_id);
    let digest = sha256_hex(bytes);
    let loc = state.active_storage_location();
    let storage = state.resolve_storage_for_location(&loc).await?;

    // Record planned object_key + storage location BEFORE storage.put so crash/restart recovery
    // can purge the staged blob even if the process dies between put and final status flip (M4).
    let pre = sqlx::query(
        "UPDATE data_export_jobs
         SET object_key = $2, storage_backend = $3, storage_endpoint = $4, storage_bucket = $5,
             consented_dm_user_ids = $6
         WHERE id = $1 AND status IN ('queued', 'running')",
    )
    .bind(job_id)
    .bind(&key)
    .bind(&loc.backend)
    .bind(&loc.endpoint)
    .bind(&loc.bucket)
    .bind(consented_dm_user_ids)
    .execute(&state.db)
    .await?;
    if pre.rows_affected() == 0 {
        return Ok(());
    }

    storage.put(&key, bytes).await?;
    let still_consented = all_dm_users_still_consented(&state.db, consented_dm_user_ids).await?;
    let expires_at = Utc::now() + ChronoDuration::hours(EXPORT_ARCHIVE_TTL_HOURS);
    let updated_rows = if still_consented {
        sqlx::query(
            "UPDATE data_export_jobs
             SET status = 'ready', progress_pct = 100, progress_detail = 'ready',
                 file_name = $2, object_key = $3, storage_backend = $4, storage_endpoint = $5, storage_bucket = $6,
                 size_bytes = $7, sha256 = $8, message_count = $9, channel_count = $10, file_count = $11,
                 consented_dm_users = $12, consented_dm_user_ids = $14, expires_at = $13, completed_at = now()
             WHERE id = $1 AND status IN ('queued', 'running')",
        )
        .bind(job_id)
        .bind(file_name)
        .bind(&key)
        .bind(&loc.backend)
        .bind(&loc.endpoint)
        .bind(&loc.bucket)
        .bind(bytes.len() as i64)
        .bind(&digest)
        .bind(counts.0)
        .bind(counts.1)
        .bind(counts.2)
        .bind(counts.3)
        .bind(expires_at)
        .bind(consented_dm_user_ids)
        .execute(&state.db)
        .await?
        .rows_affected()
    } else {
        let _ = sqlx::query(
            "UPDATE data_export_jobs
             SET status = 'canceled', progress_detail = 'consent_revoked', completed_at = COALESCE(completed_at, now())
             WHERE id = $1 AND status IN ('queued', 'running')",
        )
        .bind(job_id)
        .execute(&state.db)
        .await;
        0
    };
    if updated_rows == 0 {
        // Job was canceled or DM consent was revoked mid-upload: delete immediately, and enqueue durable cleanup retry if delete fails (M4).
        if storage.delete(&key).await.is_ok() {
            let _ = sqlx::query(
                "UPDATE data_export_jobs SET object_key = NULL WHERE id = $1 AND object_key = $2",
            )
            .bind(job_id)
            .bind(&key)
            .execute(&state.db)
            .await;
        } else {
            let _ = crate::files::enqueue_storage_object_cleanup(
                &state.db,
                job_id,
                &key,
                &loc,
                std::time::Duration::from_secs(60),
            )
            .await;
        }
    }
    Ok(())
}

struct ExportMemTracker {
    reservation: crate::state::SpoolReservation,
    used_bytes: usize,
    max_bytes: usize,
    ceiling_msg: &'static str,
}

impl ExportMemTracker {
    fn new(
        budget: &std::sync::Arc<crate::state::SpoolBudget>,
        max_bytes: usize,
        ceiling_msg: &'static str,
    ) -> Result<Self> {
        let reservation = budget
            .try_reserve(0)
            .ok_or_else(|| anyhow::anyhow!("export memory budget exhausted"))?;
        Ok(Self {
            reservation,
            used_bytes: 0,
            max_bytes,
            ceiling_msg,
        })
    }

    fn reserve(&mut self, delta: usize) -> Result<()> {
        let next = self.used_bytes.saturating_add(delta);
        ensure!(next <= self.max_bytes, "{}", self.ceiling_msg);
        ensure!(
            self.reservation.try_grow(delta as u64),
            "export memory budget exceeded; try again later"
        );
        self.used_bytes = next;
        Ok(())
    }
}

async fn acquire_export_permit(
    state: &AppState,
    job_id: Uuid,
    sync_timeout: Option<std::time::Duration>,
) -> Result<Option<tokio::sync::OwnedSemaphorePermit>> {
    let deadline = sync_timeout.map(|d| tokio::time::Instant::now() + d);
    loop {
        if is_job_canceled(&state.db, job_id).await? {
            return Ok(None);
        }
        let step_timeout = match deadline {
            Some(dl) => {
                let rem = dl.saturating_duration_since(tokio::time::Instant::now());
                if rem.is_zero() {
                    anyhow::bail!("export server busy: concurrent export limit reached");
                }
                rem.min(std::time::Duration::from_millis(250))
            }
            None => std::time::Duration::from_millis(500),
        };
        match tokio::time::timeout(step_timeout, state.export_semaphore.clone().acquire_owned())
            .await
        {
            Ok(Ok(permit)) => return Ok(Some(permit)),
            Ok(Err(_)) => anyhow::bail!("export semaphore closed"),
            Err(_) => continue,
        }
    }
}

/// Paginated channel message loader (#20, #33).
/// Always applies `THREAD_ALIVE_CLAUSE` so replies under soft-deleted thread roots
/// never leak into public, personal, channel, or migration exports.
/// Enforces per-export byte ceiling and global `export_memory_budget` incrementally
/// inside the pagination loop so large channels fail fast without unbounded RAM growth.
async fn load_channel_messages(
    conn: &mut sqlx::PgConnection,
    channel_id: Uuid,
    since: Option<DateTime<Utc>>,
    _include_deleted_thread_replies: bool,
    after_seq_floor: i64,
    mem: &mut ExportMemTracker,
) -> Result<Vec<ExportedMessage>> {
    const PAGE_SIZE: i64 = 1000;
    let thread_clause = " AND (m.parent_id IS NULL OR EXISTS (SELECT 1 FROM messages pm WHERE pm.id = m.parent_id AND pm.deleted_at IS NULL AND pm.seq > $4))";
    let sql = format!(
        "SELECT m.id, m.channel_id, m.parent_id, m.sender_id, COALESCE(NULLIF(m.body ->> 'sender_name', ''), u.display_name, 'Member') AS sender_name, m.seq, m.body, m.created_at, m.edited_at
         FROM messages m
         LEFT JOIN users u ON u.id = m.sender_id
         WHERE m.channel_id = $1 AND m.deleted_at IS NULL AND m.seq > $2 AND ($3::timestamptz IS NULL OR m.created_at >= $3){thread_clause}
         ORDER BY m.seq ASC
         LIMIT {PAGE_SIZE}"
    );
    let mut out = Vec::new();
    let seq_floor = after_seq_floor.max(0);
    let mut after_seq = seq_floor;
    loop {
        let rows = sqlx::query(sqlx::AssertSqlSafe(sql.clone()))
            .bind(channel_id)
            .bind(after_seq)
            .bind(since)
            .bind(seq_floor)
            .fetch_all(&mut *conn)
            .await?;
        let fetched = rows.len();
        let mut page_bytes = 0usize;
        for r in rows {
            let seq: i64 = r.get("seq");
            after_seq = seq;
            let sender_name: String = r.get("sender_name");
            let body: Value = r.get("body");
            let est_row = body
                .to_string()
                .len()
                .saturating_add(sender_name.len())
                .saturating_add(160);
            page_bytes = page_bytes.saturating_add(est_row);
            out.push(ExportedMessage {
                id: r.get("id"),
                channel_id: r.get("channel_id"),
                parent_id: r.get("parent_id"),
                sender_id: r.get("sender_id"),
                sender_name,
                seq,
                body,
                created_at: r.get("created_at"),
                edited_at: r.get("edited_at"),
            });
        }
        if page_bytes > 0 {
            mem.reserve(page_bytes)?;
        }
        if (fetched as i64) < PAGE_SIZE {
            break;
        }
    }
    Ok(out)
}

async fn collect_referenced_file_ids(messages: &[ExportedMessage]) -> HashSet<Uuid> {
    let mut ids = HashSet::new();
    for m in messages {
        if let Some(atts) = m.body.get("attachments").and_then(Value::as_array) {
            for a in atts {
                if let Some(id) = a
                    .get("file_id")
                    .and_then(Value::as_str)
                    .and_then(|s| Uuid::parse_str(s).ok())
                {
                    ids.insert(id);
                }
            }
        }
    }
    ids
}

async fn read_file_blob(
    state: &AppState,
    object_key: &str,
    backend: Option<String>,
    endpoint: Option<String>,
    bucket: Option<String>,
) -> Option<Vec<u8>> {
    let loc = FileStorageLocation {
        backend,
        endpoint,
        bucket,
    };
    let storage = state.resolve_storage_for_location(&loc).await.ok()?;
    storage.get(object_key).await.ok()
}

async fn run_workspace_export_job(
    state: AppState,
    job_id: Uuid,
    passphrase: Option<String>,
) -> Result<()> {
    let Some(_export_permit) = acquire_export_permit(&state, job_id, None).await? else {
        return Ok(());
    };
    let mut mem = ExportMemTracker::new(
        &state.export_memory_budget,
        MAX_EXPORT_ARCHIVE_BYTES,
        "workspace export message history exceeds 512 MB streaming archive ceiling; narrow date range or split export",
    )?;
    if !update_job_progress(&state.db, job_id, 15, "collecting_channels").await? {
        return Ok(());
    }
    let job = get_export_job(&state.db, job_id)
        .await
        .map_err(|e| anyhow::anyhow!(e.to_string()))?
        .context("export job disappeared")?;
    let ws_id = job.workspace_id.context("missing workspace_id")?;
    let since = job
        .range_days
        .map(|d| Utc::now() - ChronoDuration::days(i64::from(d)));
    let max_bytes = job.max_file_bytes.unwrap_or(MAX_INLINE_ATTACHMENT_BYTES);
    let is_migration = job.scope == "workspace_migration";
    let is_slack_zip = job.format == "slack_zip";

    struct PendingBlobRow {
        id: Uuid,
        uploader_id: Uuid,
        object_key: String,
        name: String,
        mime: String,
        size: i64,
        checksum: String,
        created_at: DateTime<Utc>,
        storage_backend: Option<String>,
        storage_endpoint: Option<String>,
        storage_bucket: Option<String>,
    }

    // Read workspace metadata, Zero-Peek consent, channel visibility, messages, reactions, pins,
    // users, and file metadata inside ONE REPEATABLE READ READ ONLY MVCC snapshot so channel
    // visibility flips or consent revocations mid-export can NEVER cause TOCTOU data leaks.
    let (
        ws_name,
        ws_slug,
        consented_ids,
        consented_dm_users_in_bundle,
        msgs_by_channel,
        total_msg_count,
        reactions,
        pins,
        users,
        pending_file_rows,
    ) = {
        let mut rtx = state.db.begin().await?;
        sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ READ ONLY")
            .execute(&mut *rtx)
            .await?;

        let ws_row = sqlx::query("SELECT name, slug FROM workspaces WHERE id = $1")
            .bind(ws_id)
            .fetch_one(&mut *rtx)
            .await?;
        let (ws_name, ws_slug): (String, String) = (ws_row.get("name"), ws_row.get("slug"));

        // Determine consented active users with strict JSONB boolean check (Zero-Peek: default FALSE) (#25).
        let consent_sql = format!(
            "SELECT m.user_id
             FROM memberships m
             JOIN users u ON u.id = m.user_id
             LEFT JOIN user_preferences up ON up.user_id = m.user_id
             WHERE m.workspace_id = $1 AND m.deactivated_at IS NULL AND u.deactivated_at IS NULL
               AND {SQL_STRICT_DM_CONSENT}"
        );
        let consented_ids: HashSet<Uuid> = sqlx::query_scalar(sqlx::AssertSqlSafe(consent_sql))
            .bind(ws_id)
            .fetch_all(&mut *rtx)
            .await?
            .into_iter()
            .collect();

        // Load candidate channels according to strict Zero-Peek scope rules (#04) inside the same snapshot.
        let all_channels: Vec<ExportedChannel> = sqlx::query(
            "SELECT id, name, topic, kind, created_by, created_at, dm_key
             FROM channels WHERE workspace_id = $1 ORDER BY created_at ASC",
        )
        .bind(ws_id)
        .fetch_all(&mut *rtx)
        .await?
        .into_iter()
        .map(|r| ExportedChannel {
            id: r.get("id"),
            name: r.get("name"),
            topic: r.get("topic"),
            kind: r.get("kind"),
            created_by: r.get("created_by"),
            created_at: r.get("created_at"),
            dm_key: r.get("dm_key"),
            member_ids: Vec::new(),
        })
        .collect();

        let mut channels = Vec::new();
        let mut consented_dm_users_in_bundle = HashSet::new();
        for mut ch in all_channels {
            let all_ch_members: Vec<Uuid> = sqlx::query_scalar(
                "SELECT user_id FROM channel_members WHERE channel_id = $1 ORDER BY joined_at ASC",
            )
            .bind(ch.id)
            .fetch_all(&mut *rtx)
            .await?;
            if ch.kind == "public" {
                ch.member_ids = all_ch_members;
                channels.push(ch);
            } else if is_migration {
                // Strict Zero-Peek (#04): verify EVERY participant, historical message author,
                // reaction author, and pin author explicitly granted boolean consent within this snapshot.
                let hist_authors: Vec<Uuid> = sqlx::query_scalar(
                    "SELECT DISTINCT sender_id FROM messages WHERE channel_id = $1",
                )
                .bind(ch.id)
                .fetch_all(&mut *rtx)
                .await?;
                let reaction_authors: Vec<Uuid> = sqlx::query_scalar(
                    "SELECT DISTINCT r.user_id FROM reactions r JOIN messages m ON m.id = r.message_id WHERE m.channel_id = $1",
                )
                .bind(ch.id)
                .fetch_all(&mut *rtx)
                .await?;
                let pin_authors: Vec<Uuid> = sqlx::query_scalar(
                    "SELECT DISTINCT pinned_by FROM pinned_messages WHERE channel_id = $1",
                )
                .bind(ch.id)
                .fetch_all(&mut *rtx)
                .await?;
                let mut required_users: HashSet<Uuid> = all_ch_members.iter().copied().collect();
                required_users.extend(hist_authors);
                required_users.extend(reaction_authors);
                required_users.extend(pin_authors);
                if !required_users.is_empty()
                    && required_users.iter().all(|u| consented_ids.contains(u))
                {
                    for u in &required_users {
                        consented_dm_users_in_bundle.insert(*u);
                    }
                    ch.member_ids = all_ch_members;
                    channels.push(ch);
                }
            }
        }

        if !update_job_progress(&state.db, job_id, 45, "exporting_messages").await? {
            return Ok(());
        }

        // Paginate messages per channel inside the SAME consistent snapshot (#20, #33).
        let mut msgs_by_channel: Vec<(ExportedChannel, Vec<ExportedMessage>)> =
            Vec::with_capacity(channels.len());
        let mut exported_msg_ids: Vec<Uuid> = Vec::new();
        let mut total_msg_count = 0usize;
        for ch in channels {
            if is_job_canceled(&state.db, job_id).await? {
                return Ok(());
            }
            let ms = load_channel_messages(&mut rtx, ch.id, since, false, 0, &mut mem).await?;
            for m in &ms {
                exported_msg_ids.push(m.id);
            }
            total_msg_count += ms.len();
            msgs_by_channel.push((ch, ms));
        }

        let exported_ch_ids: Vec<Uuid> = msgs_by_channel.iter().map(|(c, _)| c.id).collect();
        let reactions: Vec<ExportedReaction> = if (is_migration || is_slack_zip)
            && !exported_msg_ids.is_empty()
        {
            sqlx::query(
                "SELECT message_id, user_id, emoji, created_at FROM reactions WHERE message_id = ANY($1) ORDER BY created_at ASC",
            )
            .bind(&exported_msg_ids)
            .fetch_all(&mut *rtx)
            .await?
            .into_iter()
            .map(|r| ExportedReaction {
                message_id: r.get("message_id"),
                user_id: r.get("user_id"),
                emoji: r.get("emoji"),
                created_at: r.get("created_at"),
            })
            .collect()
        } else {
            Vec::new()
        };
        let pins: Vec<ExportedPin> = if (is_migration || is_slack_zip)
            && !exported_ch_ids.is_empty()
            && !exported_msg_ids.is_empty()
        {
            sqlx::query(
                "SELECT channel_id, message_id, pinned_by, pinned_at FROM pinned_messages WHERE channel_id = ANY($1) AND message_id = ANY($2) ORDER BY pinned_at ASC",
            )
            .bind(&exported_ch_ids)
            .bind(&exported_msg_ids)
            .fetch_all(&mut *rtx)
            .await?
            .into_iter()
            .map(|r| ExportedPin {
                channel_id: r.get("channel_id"),
                message_id: r.get("message_id"),
                pinned_by: r.get("pinned_by"),
                pinned_at: r.get("pinned_at"),
            })
            .collect()
        } else {
            Vec::new()
        };

        let mut users: Vec<ExportedUser> = sqlx::query(
            "SELECT u.id, u.email, u.display_name, u.title, m.role,
                    (m.deactivated_at IS NOT NULL OR u.deactivated_at IS NOT NULL) AS deactivated,
                    COALESCE(m.deactivated_at, u.deactivated_at) AS deactivated_at,
                    u.created_at
             FROM memberships m
             JOIN users u ON u.id = m.user_id
             WHERE m.workspace_id = $1
             ORDER BY m.joined_at ASC",
        )
        .bind(ws_id)
        .fetch_all(&mut *rtx)
        .await?
        .into_iter()
        .map(|r| ExportedUser {
            id: r.get("id"),
            email: r.get("email"),
            display_name: r.get("display_name"),
            title: r.get("title"),
            role: r.get("role"),
            deactivated: r.get("deactivated"),
            created_at: r.get("created_at"),
            is_member: true,
            deactivated_at: r.get("deactivated_at"),
        })
        .collect();

        let mut ref_file_ids: HashSet<Uuid> = HashSet::new();
        for (_, ms) in &msgs_by_channel {
            ref_file_ids.extend(collect_referenced_file_ids(ms).await);
        }

        let mut pending_file_rows = Vec::new();
        if job.include_attachments && max_bytes > 0 && !ref_file_ids.is_empty() {
            let ref_ids_vec: Vec<Uuid> = ref_file_ids.iter().copied().collect();
            let frows = sqlx::query(
                "SELECT id, uploader_id, object_key, name, mime, size, checksum, created_at, storage_backend, storage_endpoint, storage_bucket
                 FROM files WHERE workspace_id = $1 AND id = ANY($2) AND uploaded_at IS NOT NULL ORDER BY created_at ASC",
            )
            .bind(ws_id)
            .bind(&ref_ids_vec)
            .fetch_all(&mut *rtx)
            .await?;
            for r in frows {
                pending_file_rows.push(PendingBlobRow {
                    id: r.get("id"),
                    uploader_id: r.get("uploader_id"),
                    object_key: r.get("object_key"),
                    name: r.get("name"),
                    mime: r.get("mime"),
                    size: r.get("size"),
                    checksum: r.get("checksum"),
                    created_at: r.get("created_at"),
                    storage_backend: r.get("storage_backend"),
                    storage_endpoint: r.get("storage_endpoint"),
                    storage_bucket: r.get("storage_bucket"),
                });
            }
        }

        // Include any departed historical users referenced by channels, messages, files,
        // reactions, or pins so `--import-workspace` and `slack_zip` preserve user references cleanly.
        if is_migration || is_slack_zip {
            let existing_uids: HashSet<Uuid> = users.iter().map(|u| u.id).collect();
            let mut missing_uids: HashSet<Uuid> = HashSet::new();
            for (ch, ms) in &msgs_by_channel {
                if !existing_uids.contains(&ch.created_by) {
                    missing_uids.insert(ch.created_by);
                }
                for &mid in &ch.member_ids {
                    if !existing_uids.contains(&mid) {
                        missing_uids.insert(mid);
                    }
                }
                for m in ms {
                    if !existing_uids.contains(&m.sender_id) {
                        missing_uids.insert(m.sender_id);
                    }
                }
            }
            for f in &pending_file_rows {
                if !existing_uids.contains(&f.uploader_id) {
                    missing_uids.insert(f.uploader_id);
                }
            }
            for r in &reactions {
                if !existing_uids.contains(&r.user_id) {
                    missing_uids.insert(r.user_id);
                }
            }
            for p in &pins {
                if !existing_uids.contains(&p.pinned_by) {
                    missing_uids.insert(p.pinned_by);
                }
            }
            if !missing_uids.is_empty() {
                let extra_ids: Vec<Uuid> = missing_uids.into_iter().collect();
                let extra_rows = sqlx::query(
                    "SELECT id, email, display_name, title, deactivated_at, created_at FROM users WHERE id = ANY($1)",
                )
                .bind(&extra_ids)
                .fetch_all(&mut *rtx)
                .await?;
                for r in extra_rows {
                    let deact_at: Option<DateTime<Utc>> = r.get("deactivated_at");
                    users.push(ExportedUser {
                        id: r.get("id"),
                        email: r.get("email"),
                        display_name: r.get("display_name"),
                        title: r.get("title"),
                        role: "member".into(),
                        deactivated: deact_at.is_some(),
                        created_at: r.get("created_at"),
                        is_member: false,
                        deactivated_at: deact_at,
                    });
                }
            }
        }

        // Release consistent read-only DB transaction BEFORE fetching storage objects.
        rtx.commit().await?;
        (
            ws_name,
            ws_slug,
            consented_ids,
            consented_dm_users_in_bundle,
            msgs_by_channel,
            total_msg_count,
            reactions,
            pins,
            users,
            pending_file_rows,
        )
    };

    let mut exported_files = Vec::new();
    let mut file_blobs: Vec<(String, Vec<u8>)> = Vec::new();
    let mut total_blob_bytes = 0usize;
    let consented_dm_vec: Vec<Uuid> = consented_dm_users_in_bundle.iter().copied().collect();
    if is_migration && !consented_dm_vec.is_empty() {
        let _ = sqlx::query(
            "UPDATE data_export_jobs SET consented_dm_user_ids = $2 WHERE id = $1 AND status IN ('queued', 'running')",
        )
        .bind(job_id)
        .bind(&consented_dm_vec)
        .execute(&state.db)
        .await;
    }
    if !pending_file_rows.is_empty() {
        if !update_job_progress(&state.db, job_id, 70, "packing_attachments").await? {
            return Ok(());
        }
        for f in pending_file_rows {
            if is_job_canceled(&state.db, job_id).await? {
                return Ok(());
            }
            let mut archived_path = None;
            if f.size <= max_bytes
                && f.size <= EXPORT_MAX_SINGLE_ENTRY_BYTES as i64
                && total_blob_bytes + (f.size.max(0) as usize) <= MAX_EXPORT_ARCHIVE_BYTES / 2
                && let Some(blob) = read_file_blob(
                    &state,
                    &f.object_key,
                    f.storage_backend,
                    f.storage_endpoint,
                    f.storage_bucket,
                )
                .await
                && blob.len() <= EXPORT_MAX_SINGLE_ENTRY_BYTES
                && mem.reserve(blob.len()).is_ok()
            {
                let rel = format!("blobs/{}", f.id);
                total_blob_bytes += blob.len();
                file_blobs.push((rel.clone(), blob));
                archived_path = Some(rel);
            }
            exported_files.push(ExportedFile {
                id: f.id,
                uploader_id: f.uploader_id,
                name: f.name,
                mime: f.mime,
                size: f.size,
                checksum: f.checksum,
                created_at: f.created_at,
                archived_path,
            });
        }
    }

    let date_tag = Utc::now().format("%Y%m%d").to_string();
    let slug = safe_slug(&ws_slug, "workspace");
    let consented_count = if is_migration {
        consented_ids.len() as i64
    } else {
        0
    };
    let ch_count = msgs_by_channel.len();
    let file_count = file_blobs.len();
    let consented_bundle_cnt = consented_dm_users_in_bundle.len() as i64;
    let scope_c = job.scope.clone();

    // Offload compression & encryption to blocking worker thread without blocking Tokio executor (#20).
    if !update_job_progress(&state.db, job_id, 88, "finalizing_archive").await? {
        return Ok(());
    }
    let (file_name, final_bytes) =
        tokio::task::spawn_blocking(move || -> Result<(String, Vec<u8>)> {
            let channels_only: Vec<&ExportedChannel> =
                msgs_by_channel.iter().map(|(c, _)| c).collect();
            if is_slack_zip {
                let bytes = build_slack_export_zip(
                    ws_id,
                    &users,
                    &msgs_by_channel,
                    &reactions,
                    &pins,
                    &exported_files,
                    &file_blobs,
                )?;
                Ok((format!("{slug}-slack-{date_tag}.zip"), bytes))
            } else if is_migration {
                let mut tar = TarGzWriter::new();
                let mut checksums = BTreeMap::new();
                let mut add = |path: &str, data: &[u8]| -> Result<()> {
                    checksums.insert(path.to_string(), sha256_hex(data));
                    tar.add_bytes(path, data)
                };

                // Shard JSONL streams into <= 32 MiB entries so every archive entry stays well under
                // the 128 MiB single-entry online restore limit while remaining 100% backward compatible.
                for (p, b) in
                    serialize_sharded_jsonl("data/users", users.iter(), EXPORT_JSONL_SHARD_BYTES)?
                {
                    add(&p, &b)?;
                }
                for (p, b) in serialize_sharded_jsonl(
                    "data/channels",
                    channels_only.iter().copied(),
                    EXPORT_JSONL_SHARD_BYTES,
                )? {
                    add(&p, &b)?;
                }
                let all_msgs_iter = msgs_by_channel.iter().flat_map(|(_, ms)| ms.iter());
                for (p, b) in serialize_sharded_jsonl(
                    "data/messages",
                    all_msgs_iter,
                    EXPORT_JSONL_SHARD_BYTES,
                )? {
                    add(&p, &b)?;
                }
                for (p, b) in serialize_sharded_jsonl(
                    "data/files",
                    exported_files.iter(),
                    EXPORT_JSONL_SHARD_BYTES,
                )? {
                    add(&p, &b)?;
                }
                for (p, b) in serialize_sharded_jsonl(
                    "data/reactions",
                    reactions.iter(),
                    EXPORT_JSONL_SHARD_BYTES,
                )? {
                    add(&p, &b)?;
                }
                for (p, b) in
                    serialize_sharded_jsonl("data/pins", pins.iter(), EXPORT_JSONL_SHARD_BYTES)?
                {
                    add(&p, &b)?;
                }
                for (path, blob) in &file_blobs {
                    add(path, blob)?;
                }
                let manifest = ExportManifest {
                    schema_version: 1,
                    exported_at: Utc::now(),
                    scope: scope_c,
                    workspace_id: Some(ws_id),
                    workspace_name: Some(ws_name),
                    workspace_slug: Some(ws_slug),
                    message_count: total_msg_count,
                    channel_count: ch_count,
                    file_count,
                    consented_dm_users: consented_count.max(consented_bundle_cnt),
                    file_checksums: checksums,
                };
                tar.add_bytes("manifest.json", &serde_json::to_vec_pretty(&manifest)?)?;
                let raw_tar = tar.finish()?;
                if let Some(ref pwd) = passphrase {
                    Ok((
                        format!("{slug}-{date_tag}.oar.tar.gz.enc"),
                        encrypt_archive(&raw_tar, pwd)?,
                    ))
                } else {
                    Ok((format!("{slug}-{date_tag}.oar.tar.gz"), raw_tar))
                }
            } else {
                let mut zip = ZipWriter::new();
                let mut index_entries = Vec::new();
                let mut checksums = BTreeMap::new();
                for (ch, ms) in &msgs_by_channel {
                    let cslug = safe_slug(&ch.name, &ch.id.simple().to_string());
                    let html_rel =
                        format!("channels/{cslug}-{}.html", &ch.id.simple().to_string()[..8]);
                    let html = render_channel_html(
                        &format!("#{}", ch.name),
                        &ch.topic,
                        ms,
                        Some("../index.html"),
                    );
                    checksums.insert(html_rel.clone(), sha256_hex(html.as_bytes()));
                    zip.add_bytes(&html_rel, html.as_bytes())?;
                    index_entries.push((ch.name.clone(), html_rel, ms.len()));
                }
                let idx_html = render_workspace_index_html(&ws_name, &index_entries);
                checksums.insert("index.html".into(), sha256_hex(idx_html.as_bytes()));
                zip.add_bytes("index.html", idx_html.as_bytes())?;
                let all_msgs_iter = msgs_by_channel.iter().flat_map(|(_, ms)| ms.iter());
                for (p, b) in
                    serialize_sharded_jsonl("messages", all_msgs_iter, EXPORT_JSONL_SHARD_BYTES)?
                {
                    checksums.insert(p.clone(), sha256_hex(&b));
                    zip.add_bytes(&p, &b)?;
                }
                for (p, b) in serialize_sharded_jsonl(
                    "channels",
                    channels_only.iter().copied(),
                    EXPORT_JSONL_SHARD_BYTES,
                )? {
                    checksums.insert(p.clone(), sha256_hex(&b));
                    zip.add_bytes(&p, &b)?;
                }
                for (path, blob) in &file_blobs {
                    checksums.insert(path.clone(), sha256_hex(blob));
                    zip.add_bytes(path, blob)?;
                }
                let manifest = ExportManifest {
                    schema_version: 1,
                    exported_at: Utc::now(),
                    scope: scope_c,
                    workspace_id: Some(ws_id),
                    workspace_name: Some(ws_name),
                    workspace_slug: Some(ws_slug),
                    message_count: total_msg_count,
                    channel_count: ch_count,
                    file_count,
                    consented_dm_users: 0,
                    file_checksums: checksums,
                };
                zip.add_bytes("manifest.json", &serde_json::to_vec_pretty(&manifest)?)?;
                Ok((format!("{slug}-public-{date_tag}.zip"), zip.finish()?))
            }
        })
        .await??;

    anyhow::ensure!(
        final_bytes.len() <= MAX_EXPORT_ARCHIVE_BYTES,
        "generated export archive exceeded 512 MB restore ceiling"
    );

    persist_export_archive(
        &state,
        job_id,
        &file_name,
        &final_bytes,
        (
            total_msg_count as i64,
            ch_count as i64,
            file_count as i64,
            consented_count,
        ),
        &consented_dm_vec,
    )
    .await?;
    Ok(())
}

async fn run_channel_export_job(state: AppState, job_id: Uuid) -> Result<()> {
    let Some(_export_permit) =
        acquire_export_permit(&state, job_id, Some(std::time::Duration::from_secs(5))).await?
    else {
        return Ok(());
    };
    let mut mem = ExportMemTracker::new(
        &state.export_memory_budget,
        MAX_EXPORT_ARCHIVE_BYTES,
        "channel export message payload exceeded 512 MB ceiling",
    )?;
    if !update_job_progress(&state.db, job_id, 15, "exporting_channel").await? {
        return Ok(());
    }
    let job = get_export_job(&state.db, job_id)
        .await
        .map_err(|e| anyhow::anyhow!(e.to_string()))?
        .context("channel export job disappeared")?;
    let cid = job.channel_id.context("missing channel_id")?;
    let ws_id = job.workspace_id.context("missing workspace_id")?;
    let since = job
        .range_days
        .map(|d| Utc::now() - ChronoDuration::days(i64::from(d)));
    let max_bytes = job.max_file_bytes.unwrap_or(25 * 1024 * 1024);

    // Verify requester active membership + read channel metadata, messages, and file metadata
    // within ONE REPEATABLE READ READ ONLY snapshot so permission revocation never leaks messages.
    let (cname, ctopic, msgs, pending_files) = {
        let mut rtx = state.db.begin().await?;
        sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ READ ONLY")
            .execute(&mut *rtx)
            .await?;

        let cleared_before_seq: Option<i64> = sqlx::query_scalar(
            "SELECT cm.cleared_before_seq FROM channel_members cm
             JOIN channels c ON c.id = cm.channel_id
             JOIN memberships m ON m.workspace_id = c.workspace_id AND m.user_id = cm.user_id
             JOIN users u ON u.id = cm.user_id
             JOIN workspaces w ON w.id = c.workspace_id
             WHERE cm.channel_id = $1 AND cm.user_id = $2
               AND m.deactivated_at IS NULL AND u.deactivated_at IS NULL AND w.suspended_at IS NULL",
        )
        .bind(cid)
        .bind(job.requested_by)
        .fetch_optional(&mut *rtx)
        .await?;
        let cleared_before_seq =
            cleared_before_seq.context("requester no longer has active access to channel")?;

        let crow = sqlx::query("SELECT name, topic FROM channels WHERE id = $1")
            .bind(cid)
            .fetch_one(&mut *rtx)
            .await?;
        let (cname, ctopic): (String, String) = (crow.get("name"), crow.get("topic"));
        let msgs = load_channel_messages(&mut rtx, cid, since, false, cleared_before_seq, &mut mem)
            .await?;

        let mut pending = Vec::new();
        if job.include_attachments && max_bytes > 0 {
            let ref_ids = collect_referenced_file_ids(&msgs).await;
            if !ref_ids.is_empty() {
                let ref_ids_vec: Vec<Uuid> = ref_ids.into_iter().collect();
                let frows = sqlx::query(
                    "SELECT id, object_key, name, size, storage_backend, storage_endpoint, storage_bucket FROM files WHERE workspace_id = $1 AND id = ANY($2) AND uploaded_at IS NOT NULL",
                )
                .bind(ws_id)
                .bind(&ref_ids_vec)
                .fetch_all(&mut *rtx)
                .await?;
                for r in frows {
                    pending.push((
                        r.get::<Uuid, _>("id"),
                        r.get::<String, _>("object_key"),
                        r.get::<String, _>("name"),
                        r.get::<i64, _>("size"),
                        r.get::<Option<String>, _>("storage_backend"),
                        r.get::<Option<String>, _>("storage_endpoint"),
                        r.get::<Option<String>, _>("storage_bucket"),
                    ));
                }
            }
        }
        rtx.commit().await?;
        (cname, ctopic, msgs, pending)
    };

    if !update_job_progress(&state.db, job_id, 45, "collecting_attachments").await? {
        return Ok(());
    }
    let mut file_blobs: Vec<(String, Vec<u8>)> = Vec::new();
    let mut total = 0usize;
    for (idx, (fid, okey, fname, fsize, sb, se, sbu)) in pending_files.into_iter().enumerate() {
        if idx > 0 && idx % 4 == 0 && is_job_canceled(&state.db, job_id).await? {
            return Ok(());
        }
        if fsize > max_bytes || total + (fsize.max(0) as usize) > 64 * 1024 * 1024 {
            continue;
        }
        if let Some(blob) = read_file_blob(&state, &okey, sb, se, sbu).await {
            if mem.reserve(blob.len()).is_err() {
                continue;
            }
            let safe_f = safe_attachment_filename(fid, &fname);
            total += blob.len();
            file_blobs.push((format!("attachments/{safe_f}"), blob));
        }
    }

    if !update_job_progress(&state.db, job_id, 80, "compressing").await? {
        return Ok(());
    }
    let msg_count = msgs.len() as i64;
    let file_count = file_blobs.len() as i64;
    let format_c = job.format.clone();
    let (file_name, final_bytes) =
        tokio::task::spawn_blocking(move || -> Result<(String, Vec<u8>)> {
            let cslug = safe_slug(&cname, "channel");
            let date_tag = Utc::now().format("%Y%m%d").to_string();
            let (primary_name, primary_bytes) = match format_c.as_str() {
                "markdown" => (
                    format!("{cslug}-{date_tag}.md"),
                    render_channel_markdown(&cname, &ctopic, &msgs).into_bytes(),
                ),
                "html" => (
                    format!("{cslug}-{date_tag}.html"),
                    render_channel_html(&format!("#{cname}"), &ctopic, &msgs, None).into_bytes(),
                ),
                _ => (
                    format!("{cslug}-{date_tag}.jsonl"),
                    to_jsonl(&msgs)?.into_bytes(),
                ),
            };
            if file_blobs.is_empty() {
                Ok((primary_name, primary_bytes))
            } else {
                let mut zip = ZipWriter::new();
                zip.add_bytes(&primary_name, &primary_bytes)?;
                for (p, b) in &file_blobs {
                    zip.add_bytes(p, b)?;
                }
                Ok((format!("{cslug}-{date_tag}.zip"), zip.finish()?))
            }
        })
        .await??;

    ensure!(
        final_bytes.len() <= MAX_EXPORT_ARCHIVE_BYTES,
        "generated channel export archive exceeded 512 MB ceiling"
    );

    persist_export_archive(
        &state,
        job_id,
        &file_name,
        &final_bytes,
        (msg_count, 1, file_count, 0),
        &[],
    )
    .await?;
    Ok(())
}

async fn run_personal_export_job(
    state: AppState,
    job_id: Uuid,
    include_messages: bool,
    include_profile: bool,
) -> Result<()> {
    if !update_job_progress(&state.db, job_id, 20, "collecting_personal_data").await? {
        return Ok(());
    }
    let job = get_export_job(&state.db, job_id)
        .await
        .map_err(|e| anyhow::anyhow!(e.to_string()))?
        .context("personal export job disappeared")?;
    let Some(_export_permit) = acquire_export_permit(&state, job_id, None).await? else {
        return Ok(());
    };
    let mut mem = ExportMemTracker::new(
        &state.export_memory_budget,
        MAX_EXPORT_ARCHIVE_BYTES,
        "personal export message payload exceeded 512 MB ceiling",
    )?;
    let uid = job.requested_by;

    // Collect profile, active-membership channels, messages, and file metadata in ONE
    // REPEATABLE READ READ ONLY snapshot so mid-export membership revocation cannot leak data.
    let (profile_opt, ch_data, pending_files) = {
        let mut rtx = state.db.begin().await?;
        sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ READ ONLY")
            .execute(&mut *rtx)
            .await?;

        let profile_opt = if include_profile {
            let urow = sqlx::query(
                "SELECT id, email, display_name, title, email_verified, created_at FROM users WHERE id = $1",
            )
            .bind(uid)
            .fetch_one(&mut *rtx)
            .await?;
            let pref_data: Option<Value> =
                sqlx::query_scalar("SELECT data FROM user_preferences WHERE user_id = $1")
                    .bind(uid)
                    .fetch_optional(&mut *rtx)
                    .await?;
            Some(json!({
                "id": urow.get::<Uuid, _>("id"),
                "email": urow.get::<String, _>("email"),
                "display_name": urow.get::<String, _>("display_name"),
                "title": urow.get::<Option<String>, _>("title"),
                "email_verified": urow.get::<bool, _>("email_verified"),
                "created_at": urow.get::<DateTime<Utc>, _>("created_at"),
                "preferences": pref_data.unwrap_or_else(|| json!({})),
            }))
        } else {
            None
        };

        let mut ch_data = Vec::new();
        if include_messages {
            if !update_job_progress(&state.db, job_id, 55, "exporting_messages").await? {
                return Ok(());
            }
            let chs = sqlx::query(
                "SELECT c.id, c.workspace_id, c.name, c.topic, cm.cleared_before_seq, w.slug AS ws_slug, w.name AS ws_name
                 FROM channels c
                 JOIN channel_members cm ON cm.channel_id = c.id
                 JOIN memberships m ON m.workspace_id = c.workspace_id AND m.user_id = cm.user_id
                 JOIN workspaces w ON w.id = c.workspace_id
                 WHERE cm.user_id = $1 AND m.deactivated_at IS NULL AND w.suspended_at IS NULL
                 ORDER BY c.created_at ASC",
            )
            .bind(uid)
            .fetch_all(&mut *rtx)
            .await?;
            for ch in chs {
                if is_job_canceled(&state.db, job_id).await? {
                    return Ok(());
                }
                let cid: Uuid = ch.get("id");
                let cws_id: Uuid = ch.get("workspace_id");
                let cname: String = ch.get("name");
                let ctopic: String = ch.get("topic");
                let cleared_before_seq: i64 = ch.get("cleared_before_seq");
                let ws_slug_raw: String = ch.get("ws_slug");
                let ws_name_raw: String = ch.get("ws_name");
                let ms =
                    load_channel_messages(&mut rtx, cid, None, false, cleared_before_seq, &mut mem)
                        .await?;
                ch_data.push((cid, cws_id, cname, ctopic, ws_slug_raw, ws_name_raw, ms));
            }
        }

        let mut pending_files = Vec::new();
        if job.include_attachments {
            let frows = sqlx::query(
                "SELECT f.id, f.object_key, f.name, f.size, f.storage_backend, f.storage_endpoint, f.storage_bucket
                 FROM files f
                 JOIN memberships m ON m.workspace_id = f.workspace_id AND m.user_id = f.uploader_id
                 JOIN workspaces w ON w.id = f.workspace_id
                 WHERE f.uploader_id = $1 AND f.uploaded_at IS NOT NULL
                   AND m.deactivated_at IS NULL AND w.suspended_at IS NULL
                   AND (
                       EXISTS (
                           SELECT 1
                           FROM messages m_vis
                           JOIN channels c_vis ON c_vis.id = m_vis.channel_id
                           JOIN channel_members cm_vis
                             ON cm_vis.channel_id = m_vis.channel_id AND cm_vis.user_id = $1
                           WHERE c_vis.workspace_id = f.workspace_id
                             AND m_vis.deleted_at IS NULL
                             AND m_vis.seq > cm_vis.cleared_before_seq
                             AND (
                                 m_vis.parent_id IS NULL
                                 OR EXISTS (
                                     SELECT 1 FROM messages pm_vis
                                     WHERE pm_vis.id = m_vis.parent_id
                                       AND pm_vis.deleted_at IS NULL
                                       AND pm_vis.seq > cm_vis.cleared_before_seq
                                 )
                             )
                             AND (m_vis.body -> 'attachments') @> jsonb_build_array(jsonb_build_object('file_id', f.id::text))
                       )
                       OR NOT EXISTS (
                           SELECT 1
                           FROM messages m_clr
                           JOIN channel_members cm_clr
                             ON cm_clr.channel_id = m_clr.channel_id AND cm_clr.user_id = $1
                           WHERE m_clr.deleted_at IS NULL
                             AND (
                                 m_clr.seq <= cm_clr.cleared_before_seq
                                 OR (
                                     m_clr.parent_id IS NOT NULL
                                     AND EXISTS (
                                         SELECT 1 FROM messages pm_clr
                                         WHERE pm_clr.id = m_clr.parent_id
                                           AND pm_clr.deleted_at IS NULL
                                           AND pm_clr.seq <= cm_clr.cleared_before_seq
                                     )
                                 )
                             )
                             AND (m_clr.body -> 'attachments') @> jsonb_build_array(jsonb_build_object('file_id', f.id::text))
                       )
                   )
                 ORDER BY f.created_at DESC LIMIT 200",
            )
            .bind(uid)
            .fetch_all(&mut *rtx)
            .await?;
            for r in frows {
                pending_files.push((
                    r.get::<Uuid, _>("id"),
                    r.get::<String, _>("object_key"),
                    r.get::<String, _>("name"),
                    r.get::<i64, _>("size"),
                    r.get::<Option<String>, _>("storage_backend"),
                    r.get::<Option<String>, _>("storage_endpoint"),
                    r.get::<Option<String>, _>("storage_bucket"),
                ));
            }
        }
        rtx.commit().await?;
        (profile_opt, ch_data, pending_files)
    };

    let mut file_blobs: Vec<(String, Vec<u8>)> = Vec::new();
    if !pending_files.is_empty() {
        if !update_job_progress(&state.db, job_id, 80, "packing_attachments").await? {
            return Ok(());
        }
        let mut total = 0usize;
        for (fid, okey, fname, fsize, sb, se, sbu) in pending_files {
            if is_job_canceled(&state.db, job_id).await? {
                return Ok(());
            }
            if fsize > 25 * 1024 * 1024 || total + (fsize.max(0) as usize) > 64 * 1024 * 1024 {
                continue;
            }
            if let Some(blob) = read_file_blob(&state, &okey, sb, se, sbu).await {
                if mem.reserve(blob.len()).is_err() {
                    continue;
                }
                let safe_f = safe_attachment_filename(fid, &fname);
                total += blob.len();
                file_blobs.push((format!("attachments/{safe_f}"), blob));
            }
        }
    }

    let total_chs = ch_data.len();
    let total_msgs: usize = ch_data.iter().map(|(_, _, _, _, _, _, ms)| ms.len()).sum();
    let total_files = file_blobs.len();
    let format_c = job.format.clone();

    if !update_job_progress(&state.db, job_id, 90, "finalizing_archive").await? {
        return Ok(());
    }
    let (file_name, final_bytes) =
        tokio::task::spawn_blocking(move || -> Result<(String, Vec<u8>)> {
            let mut zip = ZipWriter::new();
            if let Some(profile) = profile_opt {
                zip.add_bytes("profile.json", &serde_json::to_vec_pretty(&profile)?)?;
            }
            if include_messages {
                let mut idx = Vec::new();
                let mut ch_meta = Vec::with_capacity(ch_data.len());
                for (cid, cws_id, cname, ctopic, ws_slug_raw, ws_name_raw, ms) in &ch_data {
                    let ws_seg = format!(
                        "{}-{}",
                        safe_slug(ws_slug_raw, "ws"),
                        &cws_id.simple().to_string()[..8]
                    );
                    let ch_seg = format!(
                        "{}-{}",
                        safe_slug(cname, "ch"),
                        &cid.simple().to_string()[..8]
                    );
                    let display_title = format!("{ws_name_raw} / #{cname}");
                    if format_c == "markdown" {
                        let md = render_channel_markdown(&display_title, ctopic, ms);
                        zip.add_bytes(&format!("channels/{ws_seg}/{ch_seg}.md"), md.as_bytes())?;
                    } else if format_c == "zip_html_jsonl" {
                        let rel = format!("channels/{ws_seg}/{ch_seg}.html");
                        let html = render_channel_html(
                            &display_title,
                            ctopic,
                            ms,
                            Some("../../index.html"),
                        );
                        zip.add_bytes(&rel, html.as_bytes())?;
                        idx.push((display_title, rel, ms.len()));
                    }
                    ch_meta.push(json!({
                        "channel_id": cid,
                        "workspace_id": cws_id,
                        "workspace_name": ws_name_raw,
                        "workspace_slug": ws_slug_raw,
                        "name": cname,
                        "topic": ctopic,
                        "message_count": ms.len(),
                    }));
                }
                if format_c == "zip_html_jsonl" {
                    let html = render_workspace_index_html("My OarChat Data", &idx);
                    zip.add_bytes("index.html", html.as_bytes())?;
                }
                // Always include `channels.jsonl` so `json` personal exports resolve channel names (#21).
                for (p, b) in
                    serialize_sharded_jsonl("channels", ch_meta.iter(), EXPORT_JSONL_SHARD_BYTES)?
                {
                    zip.add_bytes(&p, &b)?;
                }
                let all_msgs_iter = ch_data.iter().flat_map(|(_, _, _, _, _, _, ms)| ms.iter());
                for (p, b) in
                    serialize_sharded_jsonl("messages", all_msgs_iter, EXPORT_JSONL_SHARD_BYTES)?
                {
                    zip.add_bytes(&p, &b)?;
                }
            }
            for (path, blob) in &file_blobs {
                zip.add_bytes(path, blob)?;
            }
            let date_tag = Utc::now().format("%Y%m%d").to_string();
            Ok((
                format!("oarchat-personal-data-{date_tag}.zip"),
                zip.finish()?,
            ))
        })
        .await??;

    ensure!(
        final_bytes.len() <= MAX_EXPORT_ARCHIVE_BYTES,
        "generated personal export archive exceeded 512 MB ceiling"
    );

    persist_export_archive(
        &state,
        job_id,
        &file_name,
        &final_bytes,
        (total_msgs as i64, total_chs as i64, total_files as i64, 0),
        &[],
    )
    .await?;
    Ok(())
}

fn to_jsonl<T: Serialize>(items: &[T]) -> Result<String> {
    let mut out = String::new();
    for it in items {
        out.push_str(&serde_json::to_string(it)?);
        out.push('\n');
    }
    Ok(out)
}

/// Serialize a stream of records into sharded JSONL entries capped at `max_shard_bytes`
/// (`{stem}.jsonl`, then `{stem}-0002.jsonl`, `{stem}-0003.jsonl`, ...).
/// Single-shard outputs preserve the exact `{stem}.jsonl` path for legacy compatibility.
pub(crate) fn serialize_sharded_jsonl<T: Serialize>(
    stem: &str,
    items: impl IntoIterator<Item = T>,
    max_shard_bytes: usize,
) -> Result<Vec<(String, Vec<u8>)>> {
    let cap = max_shard_bytes.max(1024);
    let mut shards: Vec<(String, Vec<u8>)> = Vec::new();
    let mut cur: Vec<u8> = Vec::new();
    let mut idx = 1usize;

    let shard_name = |i: usize| -> String {
        if i == 1 {
            format!("{stem}.jsonl")
        } else {
            format!("{stem}-{i:04}.jsonl")
        }
    };

    for item in items {
        let mut line = serde_json::to_vec(&item)?;
        line.push(b'\n');
        ensure!(
            line.len() <= EXPORT_MAX_SINGLE_ENTRY_BYTES,
            "single JSONL record exceeds archive entry size limit"
        );
        if !cur.is_empty() && cur.len() + line.len() > cap {
            shards.push((shard_name(idx), std::mem::take(&mut cur)));
            idx += 1;
        }
        cur.extend_from_slice(&line);
    }
    if !cur.is_empty() || shards.is_empty() {
        shards.push((shard_name(idx), cur));
    }
    Ok(shards)
}

// ============================================================================
// Download Authorization, Cancel, and 24h Auto-GC
// ============================================================================

async fn authorize_export_access(
    pool: &PgPool,
    job_id: Uuid,
    actor_id: Uuid,
) -> ApiResult<(ExportJobDto, Option<String>, FileStorageLocation, Vec<Uuid>)> {
    let row = sqlx::query(
        "SELECT j.id, j.workspace_id, j.channel_id, j.channel_name, j.requested_by, COALESCE(u.display_name, 'Member') AS requester_name, j.scope, j.format, j.status, j.progress_pct, j.progress_detail, j.encrypted, j.include_attachments, j.range_days, j.max_file_bytes, j.file_name, j.size_bytes, j.sha256, j.message_count, j.channel_count, j.file_count, j.consented_dm_users, j.consented_dm_user_ids, j.error_message, j.expires_at, j.created_at, j.completed_at, j.object_key, j.storage_backend, j.storage_endpoint, j.storage_bucket FROM data_export_jobs j LEFT JOIN users u ON u.id = j.requested_by WHERE j.id = $1",
    )
    .bind(job_id)
    .fetch_optional(pool)
    .await?
    .ok_or(ApiError::NotFound)?;

    let job = row_to_export_job(&row);
    let allowed = match job.scope.as_str() {
        "personal" => job.requested_by == actor_id,
        // Re-verify active channel & workspace membership on download/inspect (#06)!
        "channel" => {
            job.requested_by == actor_id
                && match job.channel_id {
                    Some(cid) => {
                        matches!(
                            db::channel_member_workspace(pool, cid, actor_id).await,
                            Ok(Some(_))
                        )
                    }
                    None => false,
                }
        }
        "workspace_migration" => match job.workspace_id {
            Some(ws) => db::workspace_role(pool, ws, actor_id).await?.as_deref() == Some("owner"),
            None => false,
        },
        "workspace_public" => match job.workspace_id {
            Some(ws) => matches!(
                db::workspace_role(pool, ws, actor_id).await?.as_deref(),
                Some("owner" | "admin")
            ),
            None => false,
        },
        _ => false,
    };
    if !allowed {
        return Err(ApiError::Forbidden);
    }
    let okey: Option<String> = row.get("object_key");
    let loc = FileStorageLocation {
        backend: row.get("storage_backend"),
        endpoint: row.get("storage_endpoint"),
        bucket: row.get("storage_bucket"),
    };
    let consented_dm_user_ids: Vec<Uuid> = row.get("consented_dm_user_ids");
    Ok((job, okey, loc, consented_dm_user_ids))
}

async fn delete_export_object_and_clear_key(
    state: &AppState,
    job_id: Uuid,
    key: &str,
    loc: &FileStorageLocation,
) {
    let deleted = match state.resolve_storage_for_location(loc).await {
        Ok(storage) => match storage.delete(key).await {
            Ok(()) => true,
            Err(_) => !storage.exists(key).await.unwrap_or(true),
        },
        Err(_) => false,
    };
    if deleted {
        let _ = sqlx::query(
            "UPDATE data_export_jobs SET object_key = NULL WHERE id = $1 AND object_key = $2",
        )
        .bind(job_id)
        .bind(key)
        .execute(&state.db)
        .await;
    } else {
        let _ = crate::files::enqueue_storage_object_cleanup(
            &state.db,
            job_id,
            key,
            loc,
            std::time::Duration::from_secs(60),
        )
        .await;
    }
}

async fn ensure_migration_dm_consent_still_valid(
    state: &AppState,
    job: &ExportJobDto,
    consented_dm_user_ids: &[Uuid],
) -> ApiResult<()> {
    if job.scope != "workspace_migration" || consented_dm_user_ids.is_empty() {
        return Ok(());
    }
    let still_ok = all_dm_users_still_consented(&state.db, consented_dm_user_ids)
        .await
        .map_err(ApiError::Internal)?;
    if !still_ok {
        if let Some(row) = sqlx::query(
            "UPDATE data_export_jobs
             SET status = 'canceled', progress_detail = 'consent_revoked', completed_at = COALESCE(completed_at, now())
             WHERE id = $1 AND status IN ('queued', 'running', 'ready')
             RETURNING object_key, storage_backend, storage_endpoint, storage_bucket",
        )
        .bind(job.id)
        .fetch_optional(&state.db)
        .await?
            && let Some(key) = row.get::<Option<String>, _>("object_key")
        {
            let loc = FileStorageLocation {
                backend: row.get("storage_backend"),
                endpoint: row.get("storage_endpoint"),
                bucket: row.get("storage_bucket"),
            };
            delete_export_object_and_clear_key(state, job.id, &key, &loc).await;
        }
        return Err(ApiError::conflict(
            "export_consent_revoked",
            "已有成员撤回私密频道/私信导出授权，该归档已自动失效并销毁",
        ));
    }
    Ok(())
}

/// Immediately invalidates/cancels queued, running, and ready `workspace_migration`
/// export archives affected when a user withdraws `export_dm_consent`.
pub async fn invalidate_migration_exports_for_revoked_consent(
    state: &AppState,
    user_id: Uuid,
) -> Result<usize> {
    let rows = sqlx::query(
        "UPDATE data_export_jobs j
         SET status = 'canceled', progress_detail = 'consent_revoked', completed_at = COALESCE(completed_at, now())
         WHERE j.scope = 'workspace_migration'
           AND j.status IN ('queued', 'running', 'ready')
           AND (
               $1 = ANY(j.consented_dm_user_ids)
               OR (
                   j.status IN ('queued', 'running')
                   AND j.workspace_id IS NOT NULL
                   AND EXISTS (
                       SELECT 1 FROM memberships m
                       WHERE m.workspace_id = j.workspace_id
                         AND m.user_id = $1
                         AND m.deactivated_at IS NULL
                   )
               )
           )
         RETURNING j.id, j.object_key, j.storage_backend, j.storage_endpoint, j.storage_bucket",
    )
    .bind(user_id)
    .fetch_all(&state.db)
    .await?;
    let count = rows.len();
    for r in rows {
        let jid: Uuid = r.get("id");
        if let Some(key) = r.get::<Option<String>, _>("object_key") {
            let loc = FileStorageLocation {
                backend: r.get("storage_backend"),
                endpoint: r.get("storage_endpoint"),
                bucket: r.get("storage_bucket"),
            };
            delete_export_object_and_clear_key(state, jid, &key, &loc).await;
        }
    }
    Ok(count)
}

pub async fn get_authorized_export_job(
    pool: &PgPool,
    job_id: Uuid,
    actor_id: Uuid,
) -> ApiResult<ExportJobDto> {
    let (job, _, _, _) = authorize_export_access(pool, job_id, actor_id).await?;
    Ok(job)
}

pub async fn get_download_url(
    state: &AppState,
    job_id: Uuid,
    actor_id: Uuid,
    ip: Option<String>,
) -> ApiResult<ExportDownloadUrlResponse> {
    let (job, okey, loc, dm_uids) = authorize_export_access(&state.db, job_id, actor_id).await?;
    ensure_migration_dm_consent_still_valid(state, &job, &dm_uids).await?;
    if job.status != "ready" {
        return Err(ApiError::conflict(
            "export_not_ready",
            "导出文件尚未就绪或已过期",
        ));
    }
    if job.expires_at.is_some_and(|e| e <= Utc::now()) {
        return Err(ApiError::conflict(
            "export_expired",
            "导出文件已超过 24 小时有效期并被销毁",
        ));
    }
    let key = okey.ok_or(ApiError::NotFound)?;
    let storage = state.resolve_storage_for_location(&loc).await?;
    let mut direct_url = None;
    let mut expires_at = None;
    let safe_export_name: String = job
        .file_name
        .as_deref()
        .unwrap_or("oarchat-export.tar.gz")
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
        .collect();
    let export_disp = if safe_export_name.is_empty() {
        "attachment".to_string()
    } else {
        format!("attachment; filename=\"{safe_export_name}\"")
    };
    if storage.backend_kind() == "s3"
        && let Ok(Some(url)) = storage.presign_get_with_headers(
            &key,
            EXPORT_DOWNLOAD_URL_TTL_SECS,
            Some(&export_disp),
            Some("application/octet-stream"),
        )
    {
        direct_url = Some(url);
        expires_at =
            Some(Utc::now() + ChronoDuration::seconds(EXPORT_DOWNLOAD_URL_TTL_SECS as i64));
    }
    audit::log(
        &state.db,
        job.workspace_id,
        Some(actor_id),
        "workspace.export.downloaded",
        "export_job",
        job_id.to_string(),
        json!({ "scope": job.scope, "file_name": job.file_name, "sha256": job.sha256 }),
        ip,
    )
    .await;
    Ok(ExportDownloadUrlResponse {
        job_id,
        file_name: job
            .file_name
            .unwrap_or_else(|| format!("oarchat-export-{job_id}.zip")),
        direct_url,
        fallback_url: format!("/v1/exports/{job_id}/download"),
        expires_at,
        sha256: job.sha256,
    })
}

pub async fn open_export_download_stream(
    state: &AppState,
    job_id: Uuid,
    actor_id: Uuid,
    ip: Option<String>,
) -> ApiResult<(String, Option<i64>, crate::storage::ByteStream)> {
    let (job, okey, loc, dm_uids) = authorize_export_access(&state.db, job_id, actor_id).await?;
    ensure_migration_dm_consent_still_valid(state, &job, &dm_uids).await?;
    if job.status != "ready" || job.expires_at.is_some_and(|e| e <= Utc::now()) {
        return Err(ApiError::conflict(
            "export_expired",
            "导出文件不可用或已过期",
        ));
    }
    let key = okey.ok_or(ApiError::NotFound)?;
    let storage = state.resolve_storage_for_location(&loc).await?;
    let stream = storage
        .get_stream(&key)
        .await
        .map_err(|_| ApiError::NotFound)?;
    audit::log(
        &state.db,
        job.workspace_id,
        Some(actor_id),
        "workspace.export.downloaded",
        "export_job",
        job_id.to_string(),
        json!({ "scope": job.scope, "file_name": job.file_name, "bytes": job.size_bytes }),
        ip,
    )
    .await;
    Ok((
        job.file_name
            .unwrap_or_else(|| format!("oarchat-export-{job_id}.zip")),
        job.size_bytes,
        stream,
    ))
}

pub async fn cancel_export_job(
    state: &AppState,
    job_id: Uuid,
    actor_id: Uuid,
    ip: Option<String>,
) -> ApiResult<ExportJobDto> {
    let (job, _, _, _) = authorize_export_access(&state.db, job_id, actor_id).await?;
    // Atomically flip status to canceled FIRST while preserving `object_key` so
    // concurrent `persist_export_archive` finalization cannot leave an orphaned object.
    let updated = sqlx::query(
        "UPDATE data_export_jobs
         SET status = 'canceled', progress_detail = 'canceled', completed_at = COALESCE(completed_at, now())
         WHERE id = $1 AND status IN ('queued', 'running', 'ready')
         RETURNING object_key, storage_backend, storage_endpoint, storage_bucket",
    )
    .bind(job_id)
    .fetch_optional(&state.db)
    .await?;
    if let Some(row) = updated
        && let Some(key) = row.get::<Option<String>, _>("object_key")
    {
        let loc = FileStorageLocation {
            backend: row.get("storage_backend"),
            endpoint: row.get("storage_endpoint"),
            bucket: row.get("storage_bucket"),
        };
        delete_export_object_and_clear_key(state, job_id, &key, &loc).await;
    }
    audit::log(
        &state.db,
        job.workspace_id,
        Some(actor_id),
        "workspace.export.canceled",
        "export_job",
        job_id.to_string(),
        json!({ "scope": job.scope }),
        ip,
    )
    .await;
    get_export_job(&state.db, job_id)
        .await?
        .ok_or(ApiError::NotFound)
}

pub async fn active_export_object_keys(pool: &PgPool) -> Result<Vec<String>> {
    let keys: Vec<String> =
        sqlx::query_scalar("SELECT object_key FROM data_export_jobs WHERE object_key IS NOT NULL")
            .fetch_all(pool)
            .await?;
    Ok(keys)
}

/// Settle any stranded `queued` or `running` export jobs left behind by a server restart
/// so they no longer permanently occupy workspace concurrency quotas.
pub async fn reconcile_interrupted_exports(pool: &PgPool) -> Result<usize> {
    let res = sqlx::query(
        "UPDATE data_export_jobs
         SET status = 'failed',
             progress_detail = 'server_restarted',
             error_message = COALESCE(error_message, '导出任务因服务重启中断，请重新发起'),
             completed_at = COALESCE(completed_at, now())
         WHERE status IN ('queued', 'running')",
    )
    .execute(pool)
    .await?;
    Ok(res.rows_affected() as usize)
}

pub async fn purge_expired_exports(state: &AppState) -> Result<usize> {
    let rows = sqlx::query(
        "SELECT id, status, object_key, storage_backend, storage_endpoint, storage_bucket
         FROM data_export_jobs
         WHERE (status = 'ready' AND expires_at IS NOT NULL AND expires_at <= now())
            OR (status IN ('canceled', 'failed', 'expired') AND object_key IS NOT NULL)
         ORDER BY expires_at ASC NULLS LAST, completed_at ASC NULLS LAST, created_at ASC
         LIMIT 128",
    )
    .fetch_all(&state.db)
    .await?;
    let mut purged = 0usize;
    for r in rows {
        let id: Uuid = r.get("id");
        let status: String = r.get("status");
        let okey: Option<String> = r.get("object_key");
        let loc = FileStorageLocation {
            backend: r.get("storage_backend"),
            endpoint: r.get("storage_endpoint"),
            bucket: r.get("storage_bucket"),
        };
        let deleted = if let Some(key) = okey {
            match state.resolve_storage_for_location(&loc).await {
                Ok(storage) => match storage.delete(&key).await {
                    Ok(()) => true,
                    Err(_) => !storage.exists(&key).await.unwrap_or(true),
                },
                Err(_) => false,
            }
        } else {
            true
        };
        // Never clear object_key or mark expired if storage deletion failed; retry next sweep (#19)!
        if !deleted {
            continue;
        }
        if status == "ready" {
            sqlx::query(
                "UPDATE data_export_jobs SET status = 'expired', object_key = NULL, progress_detail = 'expired' WHERE id = $1",
            )
            .bind(id)
            .execute(&state.db)
            .await?;
        } else {
            sqlx::query("UPDATE data_export_jobs SET object_key = NULL WHERE id = $1")
                .bind(id)
                .execute(&state.db)
                .await?;
        }
        purged += 1;
    }
    Ok(purged)
}

// ============================================================================
// SIEM Read-Only Audit Stream Tokens (Metadata Only — Zero Message Content)
// ============================================================================

pub async fn list_siem_tokens(pool: &PgPool, workspace_id: Uuid) -> ApiResult<Vec<SiemTokenDto>> {
    let rows = sqlx::query(
        "SELECT t.id, t.workspace_id, t.name, t.token_prefix, t.created_by, u.display_name AS creator_name, t.last_used_at, t.revoked_at, t.created_at
         FROM siem_audit_tokens t
         LEFT JOIN users u ON u.id = t.created_by
         WHERE t.workspace_id = $1 AND t.revoked_at IS NULL
         ORDER BY t.created_at DESC",
    )
    .bind(workspace_id)
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|r| SiemTokenDto {
            id: r.get("id"),
            workspace_id: r.get("workspace_id"),
            name: r.get("name"),
            token_prefix: r.get("token_prefix"),
            created_by: r.get("created_by"),
            creator_name: r.get("creator_name"),
            last_used_at: r.get("last_used_at"),
            revoked_at: r.get("revoked_at"),
            created_at: r.get("created_at"),
        })
        .collect())
}

pub async fn create_siem_token(
    pool: &PgPool,
    workspace_id: Uuid,
    actor_id: Uuid,
    raw_name: &str,
    ip: Option<String>,
) -> ApiResult<CreatedSiemTokenDto> {
    create_siem_token_with_mode(pool, workspace_id, actor_id, raw_name, ip, false).await
}

pub async fn create_siem_token_with_snap(
    pool: &PgPool,
    workspace_id: Uuid,
    actor_id: Uuid,
    raw_name: &str,
    ip: Option<String>,
    snap: &crate::dynamic_config::RuntimeSnapshot,
) -> ApiResult<CreatedSiemTokenDto> {
    if !matches!(
        db::workspace_role(pool, workspace_id, actor_id)
            .await?
            .as_deref(),
        Some("owner" | "admin")
    ) {
        return Err(ApiError::Forbidden);
    }
    crate::billing::require_audit_export_siem_for_snap(pool, workspace_id, snap).await?;
    create_siem_token_authorized(pool, workspace_id, actor_id, raw_name, ip).await
}

pub async fn create_siem_token_with_mode(
    pool: &PgPool,
    workspace_id: Uuid,
    actor_id: Uuid,
    raw_name: &str,
    ip: Option<String>,
    self_hosted_unrestricted: bool,
) -> ApiResult<CreatedSiemTokenDto> {
    if !matches!(
        db::workspace_role(pool, workspace_id, actor_id)
            .await?
            .as_deref(),
        Some("owner" | "admin")
    ) {
        return Err(ApiError::Forbidden);
    }
    // Enforce workspace plan entitlement `audit_export_siem` before minting SIEM tokens.
    crate::billing::require_audit_export_siem_for_mode(
        pool,
        workspace_id,
        self_hosted_unrestricted,
    )
    .await?;
    create_siem_token_authorized(pool, workspace_id, actor_id, raw_name, ip).await
}

async fn create_siem_token_authorized(
    pool: &PgPool,
    workspace_id: Uuid,
    actor_id: Uuid,
    raw_name: &str,
    ip: Option<String>,
) -> ApiResult<CreatedSiemTokenDto> {
    let name = raw_name.trim();
    if name.is_empty() || name.chars().count() > 64 {
        return Err(bad_req(
            "invalid_siem_name",
            "SIEM 令牌名称长度需在 1-64 个字符之间",
        ));
    }
    let mut rnd = [0u8; 24];
    rand::rngs::OsRng.fill_bytes(&mut rnd);
    let raw_token = format!("oar_siem_{}", hex::encode(rnd));
    let prefix = format!(
        "{}••••{}",
        &raw_token[..13],
        &raw_token[raw_token.len() - 4..]
    );
    let hash = sha256_hex(raw_token.as_bytes());
    let id = Uuid::new_v4();
    let row = sqlx::query(
        "INSERT INTO siem_audit_tokens (id, workspace_id, name, token_prefix, token_hash, created_by)
         VALUES ($1, $2, $3, $4, $5, $6)
         RETURNING created_at",
    )
    .bind(id)
    .bind(workspace_id)
    .bind(name)
    .bind(&prefix)
    .bind(&hash)
    .bind(actor_id)
    .fetch_one(pool)
    .await?;
    let creator_name: Option<String> =
        sqlx::query_scalar("SELECT display_name FROM users WHERE id = $1")
            .bind(actor_id)
            .fetch_optional(pool)
            .await?;
    audit::log(
        pool,
        Some(workspace_id),
        Some(actor_id),
        "siem.token.created",
        "siem_token",
        id.to_string(),
        json!({ "name": name, "token_prefix": prefix }),
        ip,
    )
    .await;
    Ok(CreatedSiemTokenDto {
        token: raw_token,
        item: SiemTokenDto {
            id,
            workspace_id,
            name: name.to_string(),
            token_prefix: prefix,
            created_by: actor_id,
            creator_name,
            last_used_at: None,
            revoked_at: None,
            created_at: row.get("created_at"),
        },
    })
}

pub async fn revoke_siem_token(
    pool: &PgPool,
    workspace_id: Uuid,
    token_id: Uuid,
    actor_id: Uuid,
    ip: Option<String>,
) -> ApiResult<()> {
    // Allow workspace owners/admins to revoke existing SIEM credentials on ANY plan tier
    // (including after plan downgrade) so compromised tokens are never trapped unrevocable (M3).
    if !matches!(
        db::workspace_role(pool, workspace_id, actor_id)
            .await?
            .as_deref(),
        Some("owner" | "admin")
    ) {
        return Err(ApiError::Forbidden);
    }
    let res = sqlx::query(
        "UPDATE siem_audit_tokens SET revoked_at = now() WHERE id = $1 AND workspace_id = $2 AND revoked_at IS NULL",
    )
    .bind(token_id)
    .bind(workspace_id)
    .execute(pool)
    .await?;
    if res.rows_affected() == 0 {
        return Err(ApiError::NotFound);
    }
    audit::log(
        pool,
        Some(workspace_id),
        Some(actor_id),
        "siem.token.revoked",
        "siem_token",
        token_id.to_string(),
        json!({}),
        ip,
    )
    .await;
    Ok(())
}

pub async fn verify_siem_token(
    pool: &PgPool,
    workspace_id: Uuid,
    bearer_token: &str,
) -> ApiResult<bool> {
    if !bearer_token.starts_with("oar_siem_") {
        return Ok(false);
    }
    let hash = sha256_hex(bearer_token.as_bytes());
    // Enforce live workspace suspension & active owner/admin creator status on every SIEM pull (#9).
    let row = sqlx::query(
        "SELECT t.id, t.last_used_at
         FROM siem_audit_tokens t
         JOIN workspaces w ON w.id = t.workspace_id
         JOIN memberships m ON m.workspace_id = t.workspace_id AND m.user_id = t.created_by
         JOIN users u ON u.id = t.created_by
         WHERE t.workspace_id = $1
           AND t.token_hash = $2
           AND t.revoked_at IS NULL
           AND w.suspended_at IS NULL
           AND m.deactivated_at IS NULL
           AND u.deactivated_at IS NULL
           AND m.role IN ('owner', 'admin')",
    )
    .bind(workspace_id)
    .bind(&hash)
    .fetch_optional(pool)
    .await?;
    let Some(r) = row else {
        return Ok(false);
    };
    let id: Uuid = r.get("id");
    let last_used: Option<DateTime<Utc>> = r.get("last_used_at");
    // Debounce last_used_at updates to at most once every 60s to avoid row-lock contention (#9).
    if last_used.is_none_or(|ts| ts < Utc::now() - ChronoDuration::seconds(60)) {
        let _ = sqlx::query(
            "UPDATE siem_audit_tokens
             SET last_used_at = now()
             WHERE id = $1 AND (last_used_at IS NULL OR last_used_at < now() - interval '60 seconds')",
        )
        .bind(id)
        .execute(pool)
        .await;
    }
    Ok(true)
}

// ============================================================================
// Self-Hosted CLI Workspace Importer (`oarchat-server --import-workspace`)
// ============================================================================

#[derive(Debug, Clone)]
pub struct ImportWorkspaceSummary {
    pub workspace_id: Uuid,
    pub workspace_slug: String,
    pub users_imported: usize,
    pub channels_imported: usize,
    pub messages_imported: usize,
    pub files_restored: usize,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct WorkspaceRestoreOptions {
    /// Must be explicitly enabled (`--merge-existing`) to restore into a `workspace_id` that already exists.
    pub allow_existing_workspace: bool,
    /// Must be explicitly enabled (`--allow-role-grants`) to grant `owner`/`admin` roles to pre-existing DB users.
    pub allow_existing_user_role_grants: bool,
}

pub async fn import_workspace_archive(
    pool: &PgPool,
    archive_path: &Path,
    storage_dir: &Path,
    passphrase: Option<&str>,
    verify_checksum: bool,
) -> Result<ImportWorkspaceSummary> {
    import_workspace_archive_with_options(
        pool,
        archive_path,
        storage_dir,
        passphrase,
        verify_checksum,
        WorkspaceRestoreOptions::default(),
    )
    .await
}

pub async fn import_workspace_archive_with_options(
    pool: &PgPool,
    archive_path: &Path,
    storage_dir: &Path,
    passphrase: Option<&str>,
    verify_checksum: bool,
    options: WorkspaceRestoreOptions,
) -> Result<ImportWorkspaceSummary> {
    let raw = tokio::fs::read(archive_path)
        .await
        .with_context(|| format!("failed to read archive `{}`", archive_path.display()))?;
    let tar_gz = if is_encrypted_archive(&raw) {
        let pwd = passphrase.context("archive is encrypted (OARENC1); pass --passphrase <pwd>")?;
        decrypt_archive(&raw, pwd)?
    } else {
        raw
    };
    let entries = parse_tar_gz(&tar_gz)?;
    let manifest_bytes = entries
        .get("manifest.json")
        .context("archive missing manifest.json")?;
    let manifest: ExportManifest =
        serde_json::from_slice(manifest_bytes).context("invalid manifest.json")?;
    ensure!(
        manifest.schema_version == 1,
        "unsupported archive schema_version {}",
        manifest.schema_version
    );
    if verify_checksum {
        for (path, expected) in &manifest.file_checksums {
            let data = entries
                .get(path)
                .with_context(|| format!("archive missing checksummed file `{path}`"))?;
            let actual = sha256_hex(data);
            ensure!(
                actual == *expected,
                "SHA-256 checksum mismatch for `{path}` (expected {expected}, got {actual})"
            );
        }
    }

    let users: Vec<ExportedUser> =
        crate::imports::parsers::collect_sharded_jsonl(&entries, "data/users")?;
    let channels: Vec<ExportedChannel> =
        crate::imports::parsers::collect_sharded_jsonl(&entries, "data/channels")?;
    let messages: Vec<ExportedMessage> =
        crate::imports::parsers::collect_sharded_jsonl(&entries, "data/messages")?;
    let files: Vec<ExportedFile> =
        crate::imports::parsers::collect_sharded_jsonl(&entries, "data/files")?;
    let reactions: Vec<ExportedReaction> =
        crate::imports::parsers::collect_sharded_jsonl(&entries, "data/reactions")?;
    let pins: Vec<ExportedPin> =
        crate::imports::parsers::collect_sharded_jsonl(&entries, "data/pins")?;

    let ws_id = manifest.workspace_id.unwrap_or_else(Uuid::new_v4);
    let ws_name = manifest
        .workspace_name
        .unwrap_or_else(|| "Imported Workspace".to_string());
    let base_slug = manifest
        .workspace_slug
        .unwrap_or_else(|| safe_slug(&ws_name, "imported"));

    let placeholder_hash =
        crate::auth::hash_password_limited(&format!("locked-{}", Uuid::new_v4()))
            .await
            .map_err(|e| anyhow::anyhow!("{e}"))?;
    let mut tx = pool.begin().await?;
    let mut written_paths: Vec<std::path::PathBuf> = Vec::new();
    let restore_outcome: Result<ImportWorkspaceSummary> = async {
        let ws_exists: bool =
            sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM workspaces WHERE id = $1)")
                .bind(ws_id)
                .fetch_one(&mut *tx)
                .await?;
        if ws_exists && !options.allow_existing_workspace {
            anyhow::bail!(
                "refusing to restore archive into existing workspace `{ws_id}`; pass --merge-existing to opt in"
            );
        }
        let mut users_imported = 0usize;
        let mut owner_id = None;
        let mut user_id_map: HashMap<Uuid, Uuid> = HashMap::new();
        let mut preexisting_user_ids: HashSet<Uuid> = HashSet::new();
        for u in &users {
            let resolved_id: Uuid = if let Some(existing_id) = sqlx::query_scalar::<_, Uuid>(
                "SELECT id FROM users WHERE id = $1 OR lower(email) = lower($2) ORDER BY (id = $1) DESC LIMIT 1",
            )
            .bind(u.id)
            .bind(&u.email)
            .fetch_optional(&mut *tx)
            .await?
            {
                preexisting_user_ids.insert(existing_id);
                existing_id
            } else {
                let deact_at = u
                    .deactivated_at
                    .or_else(|| (u.deactivated && !u.is_member).then(Utc::now));
                let res = sqlx::query(
                    "INSERT INTO users (id, email, display_name, password_hash, title, deactivated_at, created_at)
                     VALUES ($1, $2, $3, $4, $5, $6, $7)
                     ON CONFLICT (id) DO NOTHING",
                )
                .bind(u.id)
                .bind(&u.email)
                .bind(&u.display_name)
                .bind(&placeholder_hash)
                .bind(&u.title)
                .bind(deact_at)
                .bind(u.created_at)
                .execute(&mut *tx)
                .await?;
                if res.rows_affected() > 0 {
                    users_imported += 1;
                }
                u.id
            };
            user_id_map.insert(u.id, resolved_id);
            if u.is_member && u.role == "owner" && owner_id.is_none() {
                owner_id = Some(resolved_id);
            }
        }
        let remap_uid = |id: Uuid| -> Uuid { user_id_map.get(&id).copied().unwrap_or(id) };
        let creator_id = owner_id
            .or_else(|| users.first().map(|u| remap_uid(u.id)))
            .context("archive contains no users")?;
        let ws_slug = if sqlx::query_scalar::<_, i64>(
            "SELECT count(*) FROM workspaces WHERE slug = $1 AND id <> $2",
        )
        .bind(&base_slug)
        .bind(ws_id)
        .fetch_one(&mut *tx)
        .await?
            > 0
        {
            format!("{base_slug}-{}", &ws_id.simple().to_string()[..6])
        } else {
            base_slug
        };
        sqlx::query(
            "INSERT INTO workspaces (id, name, slug, created_by) VALUES ($1, $2, $3, $4) ON CONFLICT (id) DO NOTHING",
        )
        .bind(ws_id)
        .bind(&ws_name)
        .bind(&ws_slug)
        .bind(creator_id)
        .execute(&mut *tx)
        .await?;

        for u in users.iter().filter(|u| u.is_member) {
            let mapped_uid = remap_uid(u.id);
            let archive_role = match u.role.as_str() {
                "owner" | "admin" | "member" => u.role.as_str(),
                _ => "member",
            };
            let existing_ws_role: Option<String> = sqlx::query_scalar(
                "SELECT role FROM memberships WHERE workspace_id = $1 AND user_id = $2",
            )
            .bind(ws_id)
            .bind(mapped_uid)
            .fetch_optional(&mut *tx)
            .await?;
            let role = if existing_ws_role.is_none()
                && preexisting_user_ids.contains(&mapped_uid)
                && matches!(archive_role, "owner" | "admin")
                && !options.allow_existing_user_role_grants
            {
                anyhow::bail!(
                    "refusing to grant `{archive_role}` role to pre-existing user `{mapped_uid}` in workspace `{ws_id}` without --allow-role-grants (re-run with --allow-role-grants to preserve workspace owner/admin roles)"
                );
            } else {
                archive_role
            };
            let deact_at = u.deactivated_at.or_else(|| u.deactivated.then(Utc::now));
            sqlx::query(
                "INSERT INTO memberships (workspace_id, user_id, role, deactivated_at)
                 VALUES ($1, $2, $3, $4)
                 ON CONFLICT (workspace_id, user_id) DO NOTHING",
            )
            .bind(ws_id)
            .bind(mapped_uid)
            .bind(role)
            .bind(deact_at)
            .execute(&mut *tx)
            .await?;
        }
        if !ws_exists && users.iter().any(|u| u.is_member && !u.deactivated && u.deactivated_at.is_none()) {
            let active_owners: i64 = sqlx::query_scalar(
                "SELECT count(*)::bigint FROM memberships WHERE workspace_id = $1 AND role = 'owner' AND deactivated_at IS NULL",
            )
            .bind(ws_id)
            .fetch_one(&mut *tx)
            .await?;
            if active_owners == 0 {
                anyhow::bail!(
                    "refusing to create ownerless workspace `{ws_id}`: archive contains no active owner membership"
                );
            }
        }

        // Track existing workspace channels to cleanly handle `(workspace_id, name)` & `(workspace_id, dm_key)`
        // collisions on merge restore (#10).
        let existing_chs =
            sqlx::query("SELECT id, name, kind, dm_key FROM channels WHERE workspace_id = $1")
                .bind(ws_id)
                .fetch_all(&mut *tx)
                .await?;
        let mut all_names_lower: HashSet<String> = HashSet::new();
        let mut ch_by_name_lower: HashMap<String, (Uuid, String)> = HashMap::new();
        let mut dm_by_key: HashMap<String, Uuid> = HashMap::new();
        for r in existing_chs {
            let id: Uuid = r.get("id");
            let name: String = r.get("name");
            let kind: String = r.get("kind");
            let dmk: Option<String> = r.get("dm_key");
            let lower = name.to_ascii_lowercase();
            all_names_lower.insert(lower.clone());
            if kind == "direct" {
                if let Some(k) = dmk {
                    dm_by_key.insert(k, id);
                }
            } else {
                ch_by_name_lower.insert(lower, (id, kind));
            }
        }

        let mut channels_imported = 0usize;
        let mut channel_id_map: HashMap<Uuid, Uuid> = HashMap::new();
        for c in &channels {
            let remapped_dm_key = if c.kind == "direct" {
                let mut remapped_parts: Vec<String> = c
                    .member_ids
                    .iter()
                    .map(|id| remap_uid(*id).to_string())
                    .collect();
                remapped_parts.sort();
                remapped_parts.dedup();
                if remapped_parts.len() >= 2 {
                    Some(remapped_parts.join(":"))
                } else if remapped_parts.len() == 1 {
                    Some(format!("self:{}", remapped_parts[0]))
                } else {
                    c.dm_key.clone()
                }
            } else {
                c.dm_key.clone()
            };

            let existing_by_id: Option<Uuid> =
                sqlx::query_scalar("SELECT workspace_id FROM channels WHERE id = $1")
                    .bind(c.id)
                    .fetch_optional(&mut *tx)
                    .await?;
            let target_cid = if let Some(owner_ws) = existing_by_id {
                anyhow::ensure!(
                    owner_ws == ws_id,
                    "refusing cross-workspace channel ID collision on `{}` during workspace restore",
                    c.id
                );
                c.id
            } else if c.kind == "direct"
                && let Some(ref dmk) = remapped_dm_key
                && let Some(&existing_dm) = dm_by_key.get(dmk)
            {
                existing_dm
            } else if c.kind != "direct"
                && let Some((existing_cid, ex_kind)) =
                    ch_by_name_lower.get(&c.name.to_ascii_lowercase())
                && ex_kind == &c.kind
            {
                *existing_cid
            } else {
                let mut final_name = c.name.clone();
                let mut suffix = 2u32;
                while all_names_lower.contains(&final_name.to_ascii_lowercase()) {
                    final_name = format!("{}-restored-{suffix}", c.name);
                    suffix += 1;
                }
                let final_dmk = if c.kind == "direct" {
                    remapped_dm_key.clone().map(|k| {
                        if dm_by_key.contains_key(&k) {
                            format!("{k}:{}", &c.id.simple().to_string()[..8])
                        } else {
                            k
                        }
                    })
                } else {
                    None
                };
                let res = sqlx::query(
                    "INSERT INTO channels (id, workspace_id, name, topic, kind, dm_key, created_by, created_at)
                     VALUES ($1, $2, $3, $4, $5, $6, $7, $8)
                     ON CONFLICT (id) DO NOTHING",
                )
                .bind(c.id)
                .bind(ws_id)
                .bind(&final_name)
                .bind(&c.topic)
                .bind(&c.kind)
                .bind(&final_dmk)
                .bind(remap_uid(c.created_by))
                .bind(c.created_at)
                .execute(&mut *tx)
                .await?;
                if res.rows_affected() > 0 {
                    channels_imported += 1;
                }
                let lower = final_name.to_ascii_lowercase();
                all_names_lower.insert(lower.clone());
                if c.kind == "direct" {
                    if let Some(k) = final_dmk {
                        dm_by_key.insert(k, c.id);
                    }
                } else {
                    ch_by_name_lower.insert(lower, (c.id, c.kind.clone()));
                }
                c.id
            };

            channel_id_map.insert(c.id, target_cid);
            if !c.member_ids.is_empty() {
                for &mid in &c.member_ids {
                    sqlx::query("INSERT INTO channel_members (channel_id, user_id) VALUES ($1, $2) ON CONFLICT DO NOTHING")
                        .bind(target_cid)
                        .bind(remap_uid(mid))
                        .execute(&mut *tx)
                        .await?;
                }
            } else if c.kind == "public" {
                for u in users.iter().filter(|u| u.is_member && !u.deactivated) {
                    sqlx::query("INSERT INTO channel_members (channel_id, user_id) VALUES ($1, $2) ON CONFLICT DO NOTHING")
                        .bind(target_cid)
                        .bind(remap_uid(u.id))
                        .execute(&mut *tx)
                        .await?;
                }
            }
        }

        let mut messages_imported = 0usize;
        let mut max_seq_by_ch: HashMap<Uuid, i64> = HashMap::new();
        for &target_cid in channel_id_map.values() {
            if let std::collections::hash_map::Entry::Vacant(e) = max_seq_by_ch.entry(target_cid) {
                let cur: i64 = sqlx::query_scalar(
                    "SELECT GREATEST(c.last_seq, COALESCE((SELECT MAX(seq) FROM messages WHERE channel_id = c.id), 0)) FROM channels c WHERE c.id = $1 FOR UPDATE",
                )
                .bind(target_cid)
                .fetch_one(&mut *tx)
                .await?;
                e.insert(cur);
            }
        }

        let mut valid_message_ids: HashSet<Uuid> = HashSet::new();
        let mut kept_msg_file_ids: HashSet<Uuid> = HashSet::new();
        let mut skipped_orphan_file_ids: HashSet<Uuid> = HashSet::new();
        let collect_msg_files = |body: &Value, dst: &mut HashSet<Uuid>| {
            if let Some(arr) = body.get("attachments").and_then(Value::as_array) {
                for att in arr {
                    if let Some(fid) = att
                        .get("file_id")
                        .and_then(Value::as_str)
                        .and_then(|s| Uuid::parse_str(s).ok())
                    {
                        dst.insert(fid);
                    }
                }
            }
        };
        let exported_msg_ch: HashMap<Uuid, Uuid> = messages
            .iter()
            .filter_map(|m| channel_id_map.get(&m.channel_id).map(|&tc| (m.id, tc)))
            .collect();
        let mut sorted_msgs = messages;
        sorted_msgs.sort_by_key(|m| (m.parent_id.is_some(), m.seq));
        for m in &sorted_msgs {
            let Some(&target_cid) = channel_id_map.get(&m.channel_id) else {
                anyhow::bail!(
                    "refusing message `{}` referencing channel `{}` outside restored workspace `{ws_id}`",
                    m.id,
                    m.channel_id
                );
            };
            let existing_msg: Option<Uuid> = sqlx::query_scalar(
                "SELECT c.workspace_id FROM messages msg JOIN channels c ON c.id = msg.channel_id WHERE msg.id = $1",
            )
            .bind(m.id)
            .fetch_optional(&mut *tx)
            .await?;
            if let Some(msg_ws) = existing_msg {
                anyhow::ensure!(
                    msg_ws == ws_id,
                    "refusing cross-workspace message ID collision on `{}` during workspace restore",
                    m.id
                );
                valid_message_ids.insert(m.id);
                collect_msg_files(&m.body, &mut kept_msg_file_ids);
                continue;
            }
            let safe_parent = m.parent_id.filter(|pid| {
                valid_message_ids.contains(pid) && exported_msg_ch.get(pid) == Some(&target_cid)
            });
            // Never resurrect replies whose thread root was deleted or omitted from the archive.
            if m.parent_id.is_some() && safe_parent.is_none() {
                collect_msg_files(&m.body, &mut skipped_orphan_file_ids);
                continue;
            }
            collect_msg_files(&m.body, &mut kept_msg_file_ids);
            // Resolve `(channel_id, seq)` collisions cleanly during merge restore (#10).
            let seq_taken: bool = sqlx::query_scalar(
                "SELECT EXISTS(SELECT 1 FROM messages WHERE channel_id = $1 AND seq = $2)",
            )
            .bind(target_cid)
            .bind(m.seq)
            .fetch_one(&mut *tx)
            .await?;
            let max_entry = max_seq_by_ch.entry(target_cid).or_insert(0);
            let effective_seq = if seq_taken {
                *max_entry += 1;
                *max_entry
            } else {
                if m.seq > *max_entry {
                    *max_entry = m.seq;
                }
                m.seq
            };
            let res = sqlx::query(
                "INSERT INTO messages (id, channel_id, parent_id, sender_id, seq, body, client_msg_id, created_at, edited_at)
                 VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)
                 ON CONFLICT (id) DO NOTHING",
            )
            .bind(m.id)
            .bind(target_cid)
            .bind(safe_parent)
            .bind(remap_uid(m.sender_id))
            .bind(effective_seq)
            .bind(&m.body)
            .bind(m.id)
            .bind(m.created_at)
            .bind(m.edited_at)
            .execute(&mut *tx)
            .await?;
            if res.rows_affected() > 0 {
                messages_imported += 1;
            }
            valid_message_ids.insert(m.id);
        }
        for (cid, seq) in max_seq_by_ch {
            sqlx::query(
                "UPDATE channels SET last_seq = GREATEST(last_seq, $2) WHERE id = $1 AND workspace_id = $3",
            )
            .bind(cid)
            .bind(seq)
            .bind(ws_id)
            .execute(&mut *tx)
            .await?;
        }

        for r in &reactions {
            if !valid_message_ids.contains(&r.message_id) {
                continue;
            }
            sqlx::query(
                "INSERT INTO reactions (message_id, user_id, emoji, created_at)
                 VALUES ($1, $2, $3, $4)
                 ON CONFLICT (message_id, user_id, emoji) DO NOTHING",
            )
            .bind(r.message_id)
            .bind(remap_uid(r.user_id))
            .bind(&r.emoji)
            .bind(r.created_at)
            .execute(&mut *tx)
            .await?;
        }

        for p in &pins {
            let Some(&target_cid) = channel_id_map.get(&p.channel_id) else {
                anyhow::bail!(
                    "refusing pin referencing channel `{}` outside restored workspace `{ws_id}`",
                    p.channel_id
                );
            };
            if !valid_message_ids.contains(&p.message_id) {
                continue;
            }
            sqlx::query(
                "INSERT INTO pinned_messages (channel_id, message_id, pinned_by, pinned_at)
                 VALUES ($1, $2, $3, $4)
                 ON CONFLICT (channel_id, message_id) DO NOTHING",
            )
            .bind(target_cid)
            .bind(p.message_id)
            .bind(remap_uid(p.pinned_by))
            .bind(p.pinned_at)
            .execute(&mut *tx)
            .await?;
        }

        tokio::fs::create_dir_all(storage_dir).await?;
        let orphan_only_file_ids: HashSet<Uuid> = skipped_orphan_file_ids
            .difference(&kept_msg_file_ids)
            .copied()
            .collect();
        let mut files_restored = 0usize;
        for f in &files {
            if orphan_only_file_ids.contains(&f.id) {
                continue;
            }
            // Verify file ID ownership BEFORE writing any blob to local storage_dir (H2)!
            let existing_file_ws: Option<Uuid> =
                sqlx::query_scalar("SELECT workspace_id FROM files WHERE id = $1")
                    .bind(f.id)
                    .fetch_optional(&mut *tx)
                    .await?;
            if let Some(ex_ws) = existing_file_ws {
                anyhow::ensure!(
                    ex_ws == ws_id,
                    "refusing cross-workspace file ID collision on `{}` during workspace restore",
                    f.id
                );
                continue;
            }
            // Only insert `files` rows when binary blob is present and verified against size & checksum;
            // explicitly mark `storage_backend = 'local'` so S3-configured deployments never 404 (#10)!
            let Some(ref rel) = f.archived_path else {
                continue;
            };
            let Some(blob) = entries.get(rel) else {
                continue;
            };
            let actual_size = blob.len() as i64;
            ensure!(
                actual_size == f.size,
                "restored file `{}` size mismatch (expected {}, got {})",
                f.id,
                f.size,
                actual_size
            );
            let actual_sha = sha256_hex(blob);
            let f_sha = f.checksum.trim();
            if f_sha.len() == 64 && f_sha.chars().all(|c| c.is_ascii_hexdigit()) {
                ensure!(
                    actual_sha.eq_ignore_ascii_case(f_sha),
                    "restored file `{}` SHA-256 mismatch",
                    f.id
                );
            }
            let okey = format!("imp-{}", f.id.simple());
            let dest_path = storage_dir.join(&okey);
            tokio::fs::write(&dest_path, blob).await?;
            written_paths.push(dest_path);

            let fres = sqlx::query(
                "INSERT INTO files (id, workspace_id, uploader_id, object_key, name, mime, size, checksum, storage_backend, created_at, uploaded_at)
                 VALUES ($1, $2, $3, $4, $5, $6, $7, $8, 'local', $9, now())
                 ON CONFLICT (id) DO NOTHING",
            )
            .bind(f.id)
            .bind(ws_id)
            .bind(remap_uid(f.uploader_id))
            .bind(&okey)
            .bind(&f.name)
            .bind(&f.mime)
            .bind(actual_size)
            .bind(&actual_sha)
            .bind(f.created_at)
            .execute(&mut *tx)
            .await?;
            if fres.rows_affected() > 0 {
                files_restored += 1;
            }
        }

        Ok(ImportWorkspaceSummary {
            workspace_id: ws_id,
            workspace_slug: ws_slug,
            users_imported,
            channels_imported,
            messages_imported,
            files_restored,
        })
    }
    .await;

    match restore_outcome {
        Ok(summary) => {
            if let Err(err) = tx.commit().await {
                for p in written_paths {
                    let _ = tokio::fs::remove_file(p).await;
                }
                return Err(err.into());
            }
            Ok(summary)
        }
        Err(err) => {
            let _ = tx.rollback().await;
            for p in written_paths {
                let _ = tokio::fs::remove_file(p).await;
            }
            Err(err)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    #[test]
    fn tar_gz_and_aes256_gcm_roundtrip_and_rejects_wrong_passphrase() {
        let mut w = TarGzWriter::new();
        w.add_bytes("manifest.json", br#"{"schema_version":1}"#)
            .unwrap();
        w.add_bytes("data/messages.jsonl", "你好 OarChat\n".as_bytes())
            .unwrap();
        let archive = w.finish().unwrap();

        let parsed = parse_tar_gz(&archive).unwrap();
        assert_eq!(parsed["manifest.json"], br#"{"schema_version":1}"#);
        assert_eq!(parsed["data/messages.jsonl"], "你好 OarChat\n".as_bytes());

        let enc = encrypt_archive(&archive, "correct-horse-battery").unwrap();
        assert!(is_encrypted_archive(&enc));
        assert!(decrypt_archive(&enc, "wrong-passphrase").is_err());

        let mut tampered = enc.clone();
        let last = tampered.len() - 1;
        tampered[last] ^= 0xFF;
        assert!(decrypt_archive(&tampered, "correct-horse-battery").is_err());

        let dec = decrypt_archive(&enc, "correct-horse-battery").unwrap();
        assert_eq!(dec, archive);
    }

    #[test]
    fn zip_writer_produces_valid_pkzip_structure() {
        let mut z = ZipWriter::new();
        z.add_bytes("index.html", b"<html><body>OarChat Archive</body></html>")
            .unwrap();
        z.add_bytes("channels/产品设计.md", "# 产品设计\nhello\n".as_bytes())
            .unwrap();
        let out = z.finish().unwrap();
        assert!(out.starts_with(&0x0403_4b50u32.to_le_bytes()));
        assert!(out.windows(4).any(|w| w == 0x0605_4b50u32.to_le_bytes()));
    }

    #[test]
    fn rejects_path_traversal_in_archive_entries() {
        assert!(validate_archive_entry_path("../etc/passwd").is_err());
        assert!(validate_archive_entry_path("/abs/path").is_err());
        assert!(validate_archive_entry_path("a/../b").is_err());
        assert!(validate_archive_entry_path("data/messages.jsonl").is_ok());
    }

    #[test]
    fn sharded_jsonl_roundtrips_through_cli_and_online_oarchat_parsers() {
        let ts = Utc.with_ymd_and_hms(2026, 12, 19, 10, 15, 0).unwrap();
        let uid = Uuid::new_v4();
        let cid = Uuid::new_v4();
        let ws_id = Uuid::new_v4();
        let user = ExportedUser {
            id: uid,
            email: "shard@oarchat.test".into(),
            display_name: "Sharder".into(),
            title: None,
            role: "owner".into(),
            deactivated: false,
            created_at: ts,
            is_member: true,
            deactivated_at: None,
        };
        let ch = ExportedChannel {
            id: cid,
            name: "sharded".into(),
            topic: "".into(),
            kind: "public".into(),
            created_by: uid,
            created_at: ts,
            dm_key: None,
            member_ids: vec![uid],
        };
        let msgs: Vec<ExportedMessage> = (1..=25)
            .map(|i| ExportedMessage {
                id: Uuid::new_v4(),
                channel_id: cid,
                parent_id: None,
                sender_id: uid,
                sender_name: "Sharder".into(),
                seq: i,
                body: json!({ "text": format!("msg-{i}-{}", "x".repeat(120)) }),
                created_at: ts,
                edited_at: None,
            })
            .collect();

        // Force multiple shards using a 1024-byte cap so data/messages.jsonl + data/messages-0002.jsonl... are emitted.
        let shards = serialize_sharded_jsonl("data/messages", msgs.iter(), 1024).unwrap();
        assert!(
            shards.len() >= 3,
            "expected >=3 shards with 1024B cap, got {}",
            shards.len()
        );
        assert_eq!(shards[0].0, "data/messages.jsonl");
        assert_eq!(shards[1].0, "data/messages-0002.jsonl");

        let mut tar = TarGzWriter::new();
        let mut checksums = BTreeMap::new();
        let mut add = |p: &str, d: &[u8]| {
            checksums.insert(p.to_string(), sha256_hex(d));
            tar.add_bytes(p, d).unwrap();
        };
        add("data/users.jsonl", to_jsonl(&[user]).unwrap().as_bytes());
        add("data/channels.jsonl", to_jsonl(&[ch]).unwrap().as_bytes());
        for (p, b) in &shards {
            add(p, b);
        }
        add("data/files.jsonl", b"");
        add("data/reactions.jsonl", b"");
        add("data/pins.jsonl", b"");
        let manifest = ExportManifest {
            schema_version: 1,
            exported_at: ts,
            scope: "workspace_migration".into(),
            workspace_id: Some(ws_id),
            workspace_name: Some("ShardWS".into()),
            workspace_slug: Some("shard-ws".into()),
            message_count: msgs.len(),
            channel_count: 1,
            file_count: 0,
            consented_dm_users: 0,
            file_checksums: checksums,
        };
        tar.add_bytes("manifest.json", &serde_json::to_vec(&manifest).unwrap())
            .unwrap();
        let raw = tar.finish().unwrap();

        // Both CLI reader (`parse_tar_gz` + `collect_sharded_jsonl`) and online importer (`parse_oarchat_archive`) recover all 25 messages.
        let parsed_entries = parse_tar_gz(&raw).unwrap();
        let cli_msgs: Vec<ExportedMessage> =
            crate::imports::parsers::collect_sharded_jsonl(&parsed_entries, "data/messages")
                .unwrap();
        assert_eq!(cli_msgs.len(), 25);

        let online_archive =
            crate::imports::parsers::parse_oarchat_archive(&raw, None, false).unwrap();
        assert_eq!(online_archive.messages.len(), 25);
        assert_eq!(online_archive.source_instance_id, ws_id.to_string());
    }

    #[test]
    fn slack_zip_export_round_trips_losslessly_through_slack_import_parser() {
        let ws_id = Uuid::new_v4();
        let alice_id = Uuid::new_v4();
        let bob_id = Uuid::new_v4();
        let pub_ch_id = Uuid::new_v4();
        let priv_ch_id = Uuid::new_v4();
        let root_msg_id = Uuid::new_v4();
        let reply_msg_id = Uuid::new_v4();
        let priv_msg_id = Uuid::new_v4();
        let file_id = Uuid::new_v4();

        let base_ts = chrono::DateTime::parse_from_rfc3339("2026-04-12T10:15:30.123456Z")
            .unwrap()
            .with_timezone(&Utc);
        let reply_ts = base_ts + ChronoDuration::seconds(90);
        let priv_ts = base_ts + ChronoDuration::days(1);

        let users = vec![
            ExportedUser {
                id: alice_id,
                email: "alice@acme.dev".into(),
                display_name: "Alice".into(),
                title: Some("Founder".into()),
                role: "owner".into(),
                deactivated: false,
                created_at: base_ts,
                is_member: true,
                deactivated_at: None,
            },
            ExportedUser {
                id: bob_id,
                email: "bob@acme.dev".into(),
                display_name: "Bob".into(),
                title: Some("Engineer".into()),
                role: "member".into(),
                deactivated: false,
                created_at: base_ts,
                is_member: true,
                deactivated_at: None,
            },
        ];

        let pub_ch = ExportedChannel {
            id: pub_ch_id,
            name: "engineering".into(),
            topic: "Core Rust & NSH".into(),
            kind: "public".into(),
            created_by: alice_id,
            created_at: base_ts,
            dm_key: None,
            member_ids: vec![alice_id, bob_id],
        };
        let priv_ch = ExportedChannel {
            id: priv_ch_id,
            name: "security-ops".into(),
            topic: "Private alerts".into(),
            kind: "private".into(),
            created_by: alice_id,
            created_at: base_ts,
            dm_key: None,
            member_ids: vec![alice_id, bob_id],
        };

        let root_msg = ExportedMessage {
            id: root_msg_id,
            channel_id: pub_ch_id,
            parent_id: None,
            sender_id: alice_id,
            sender_name: "Alice".into(),
            seq: 1,
            body: json!({
                "text": "Shipping OarChat Slack ZIP export today!",
                "attachments": [{
                    "file_id": file_id.to_string(),
                    "name": "release-notes.txt",
                    "mime": "text/plain",
                    "size": 19,
                }]
            }),
            created_at: base_ts,
            edited_at: None,
        };
        let reply_msg = ExportedMessage {
            id: reply_msg_id,
            channel_id: pub_ch_id,
            parent_id: Some(root_msg_id),
            sender_id: bob_id,
            sender_name: "Bob".into(),
            seq: 2,
            body: json!({ "text": "Verified round-trip thread reply!" }),
            created_at: reply_ts,
            edited_at: None,
        };
        let priv_msg = ExportedMessage {
            id: priv_msg_id,
            channel_id: priv_ch_id,
            parent_id: None,
            sender_id: alice_id,
            sender_name: "Alice".into(),
            seq: 1,
            body: json!({ "text": "Private channel incident summary" }),
            created_at: priv_ts,
            edited_at: None,
        };

        let reactions = vec![
            ExportedReaction {
                message_id: root_msg_id,
                user_id: alice_id,
                emoji: "🚀".into(),
                created_at: base_ts,
            },
            ExportedReaction {
                message_id: root_msg_id,
                user_id: bob_id,
                emoji: "👍".into(),
                created_at: reply_ts,
            },
        ];
        let pins = vec![ExportedPin {
            channel_id: pub_ch_id,
            message_id: root_msg_id,
            pinned_by: alice_id,
            pinned_at: base_ts,
        }];
        let blob_rel = format!("blobs/{file_id}");
        let exported_files = vec![ExportedFile {
            id: file_id,
            uploader_id: alice_id,
            name: "release-notes.txt".into(),
            mime: "text/plain".into(),
            size: 19,
            checksum: sha256_hex(b"OarChat v5.0 notes!"),
            created_at: base_ts,
            archived_path: Some(blob_rel.clone()),
        }];
        let file_blobs = vec![(blob_rel, b"OarChat v5.0 notes!".to_vec())];

        let zip_bytes = build_slack_export_zip(
            ws_id,
            &users,
            &[
                (pub_ch, vec![root_msg, reply_msg]),
                (priv_ch, vec![priv_msg]),
            ],
            &reactions,
            &pins,
            &exported_files,
            &file_blobs,
        )
        .expect("build slack zip");

        // Feed generated bytes directly into OarChat's Slack ZIP importer parser!
        let parsed = crate::imports::parsers::parse_slack_zip(&zip_bytes)
            .expect("parse generated slack zip");
        assert_eq!(parsed.users.len(), 2);
        assert_eq!(parsed.channels.len(), 2);
        assert!(
            parsed
                .channels
                .iter()
                .any(|c| c.name == "engineering" && c.kind == "public")
        );
        assert!(
            parsed
                .channels
                .iter()
                .any(|c| c.name == "security-ops" && c.kind == "private")
        );
        assert_eq!(parsed.messages.len(), 3);

        let parsed_root = parsed
            .messages
            .iter()
            .find(|m| m.text == "Shipping OarChat Slack ZIP export today!")
            .expect("root message recovered");
        assert!(parsed_root.parent_source_id.is_none());
        assert!(parsed_root.pinned);
        assert_eq!(parsed_root.created_at.timestamp(), base_ts.timestamp());
        assert_eq!(parsed_root.reactions.len(), 2);
        assert!(parsed_root.reactions.iter().any(|r| r.emoji == "🚀"));
        assert!(parsed_root.reactions.iter().any(|r| r.emoji == "👍"));
        assert_eq!(parsed_root.attachments.len(), 1);

        let parsed_reply = parsed
            .messages
            .iter()
            .find(|m| m.text == "Verified round-trip thread reply!")
            .expect("reply message recovered");
        assert_eq!(
            parsed_reply.parent_source_id.as_deref(),
            Some(parsed_root.source_id.as_str()),
            "1-level thread parent linkage must survive Slack ZIP round-trip"
        );
        assert_eq!(parsed_reply.created_at.timestamp(), reply_ts.timestamp());

        assert_eq!(parsed.files.len(), 1);
        assert_eq!(
            parsed.files[0].bytes.as_deref(),
            Some(&b"OarChat v5.0 notes!"[..])
        );
    }

    #[test]
    fn html_markdown_and_csv_renderers_escape_xss_and_formulas() {
        let ts = Utc.with_ymd_and_hms(2026, 12, 19, 10, 15, 0).unwrap();
        let msg = ExportedMessage {
            id: Uuid::new_v4(),
            channel_id: Uuid::new_v4(),
            parent_id: None,
            sender_id: Uuid::new_v4(),
            sender_name: "<script>alert(1)</script>".into(),
            seq: 1,
            body: json!({ "text": "Hello <b>world</b> & \"quotes\"" }),
            created_at: ts,
            edited_at: None,
        };
        let html = render_channel_html(
            "#design",
            "topic <img src=x>",
            std::slice::from_ref(&msg),
            None,
        );
        assert!(!html.contains("<script>alert(1)</script>"));
        assert!(html.contains("&lt;script&gt;alert(1)&lt;/script&gt;"));
        assert!(html.contains("&lt;b&gt;world&lt;/b&gt;"));

        let md = render_channel_markdown("design", "Quiet Precision", &[msg]);
        assert!(md.contains("# #design"));
        assert!(md.contains("## 2026-12-19"));

        assert_eq!(csv_escape_cell("=CMD|' /C calc'!A0"), "'=CMD|' /C calc'!A0");
        assert_eq!(csv_escape_cell("a,b\"c"), "\"a,b\"\"c\"");
    }
}
