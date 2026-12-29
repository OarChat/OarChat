use crate::db::{channel_display_name_sql, lock_workspace_memberships};
use crate::dynamic_config::PlansDomainConfig;
use crate::error::{ApiError, ApiResult};
use crate::models::FileDto;
use crate::state::{AppState, SpoolBudget};
use crate::storage::Storage;
use anyhow::Result as Res;
use chrono::{DateTime, Duration, Utc};
use sha2::{Digest, Sha256};
use sqlx::{PgPool, Postgres, Row, Transaction, postgres::PgRow};
use std::collections::HashMap;
use std::path::Path;
use std::time::{Duration as StdDuration, SystemTime};
use uuid::Uuid;

type PgTx<'a> = Transaction<'a, Postgres>;
type UtcDt = DateTime<Utc>;

pub const MAX_FILE_SIZE: i64 = 500 * 1024 * 1024;
pub const MAX_AVATAR_SIZE: i64 = 2 * 1024 * 1024;
pub const PRESIGN_TTL_MINUTES: i64 = 15;
pub const DIRECT_UPLOAD_MIN_BYTES_PER_SEC: i64 = 128 * 1024;
pub const MAX_DIRECT_UPLOAD_WINDOW_SECS: i64 = 6 * 60 * 60;
pub const FILE_PURPOSE_ATTACHMENT: &str = "attachment";
pub const FILE_PURPOSE_AVATAR: &str = "avatar";
/// Default Retina thumbnail target matching 3x mobile (`300x240pt`) & 2x desktop (`360x270pt`)
/// hero chat cards, with a `480px` short-side floor (capped at `1920px` long side) for tall screenshots.
pub const DEFAULT_THUMBNAIL_MAX_DIM: u32 = 960;
pub const MAX_UPLOADED_THUMBNAIL_BYTES: usize = 4 * 1024 * 1024;
pub(crate) const THUMBNAIL_CLEANUP_INTENT_DELAY: StdDuration = StdDuration::from_secs(120);

const FILE_COLS: &str = "id, workspace_id, uploader_id, object_key, name, mime, size, checksum, uploaded_at, presign_expires_at, upload_started_at, upload_lease, storage_backend, storage_endpoint, storage_bucket";
const MIME_SPECS: &str = "image/png:png|image/jpeg:jpg,jpeg|image/gif:gif|image/webp:webp|image/bmp:bmp|image/tiff:tif,tiff|image/heic:heic|image/heif:heif|image/avif:avif|image/svg+xml:svg|image/x-icon:ico|image/vnd.adobe.photoshop:psd|application/postscript:ai,eps|audio/mpeg:mp3|audio/wav:wav|audio/mp4:m4a,m4r|audio/aac:aac|audio/ogg:ogg,oga,opus|audio/flac:flac|audio/x-ms-wma:wma|audio/aiff:aiff,aif|audio/amr:amr|video/mp4:mp4,m4v|video/quicktime:mov|video/webm:webm|video/x-matroska:mkv|video/x-msvideo:avi|video/x-ms-wmv:wmv|video/mpeg:mpg,mpeg|video/x-flv:flv|video/3gpp:3gp|video/3gpp2:3g2|video/mp2t:mts,m2ts|video/ogg:ogv|application/vnd.apple.mpegurl:m3u8|application/pdf:pdf|application/rtf:rtf|application/epub+zip:epub|application/msword:doc|application/vnd.openxmlformats-officedocument.wordprocessingml.document:docx|application/vnd.ms-excel:xls|application/vnd.openxmlformats-officedocument.spreadsheetml.sheet:xlsx|application/vnd.ms-powerpoint:ppt|application/vnd.openxmlformats-officedocument.presentationml.presentation:pptx|application/vnd.oasis.opendocument.text:odt|application/vnd.oasis.opendocument.spreadsheet:ods|application/vnd.oasis.opendocument.presentation:odp|application/vnd.apple.pages:pages|application/vnd.apple.numbers:numbers|application/vnd.apple.keynote:key|application/vnd.ms-works:wps|text/plain:txt,log,diff,patch,ini,cfg,conf,env,properties,dart,rs,go,py,java,kt,kts,swift,m,mm,c,cc,cpp,h,hpp,cs,rb,php,lua,r,scala,zig,nim,ex,exs,erl,hs,pl,vue,svelte,astro,graphql,gql,proto,prisma,tf,hcl,nix,gradle,cmake|text/markdown:md,markdown,mkd,mkdown|text/csv:csv|text/tab-separated-values:tsv|text/html:html,htm,xhtml|text/css:css,scss,sass,less|application/xml:xml,xsl,plist,rss|application/json:json,jsonc,json5,jsonl,ndjson|application/yaml:yaml,yml|application/toml:toml|text/javascript:js,jsx,mjs,cjs|text/typescript:ts,tsx|application/sql:sql|application/x-sh:sh,bash,zsh,fish,ps1|application/zip:zip|application/gzip:gz,tgz|application/x-tar:tar|application/x-7z-compressed:7z|application/vnd.rar:rar|application/x-bzip2:bz2|application/x-xz:xz|application/zstd:zst|application/x-apple-diskimage:dmg|application/vnd.android.package-archive:apk|font/ttf:ttf|font/otf:otf|font/woff:woff|font/woff2:woff2";
const SQL_RECONCILE: &str = "SELECT id, object_key, checksum, storage_backend, storage_endpoint, storage_bucket FROM files WHERE uploaded_at IS NULL AND upload_started_at IS NULL AND needs_upload_reconcile = true AND checksum <> '' ORDER BY created_at ASC";
const SQL_DEF_WS: &str = "SELECT m.workspace_id FROM memberships m JOIN workspaces w ON w.id = m.workspace_id WHERE m.user_id = $1 AND m.deactivated_at IS NULL AND w.suspended_at IS NULL ORDER BY m.joined_at ASC LIMIT 1";
const SQL_WS_MEM: &str = "SELECT 1 FROM memberships m JOIN workspaces w ON w.id = m.workspace_id WHERE m.workspace_id = $1 AND m.user_id = $2 AND m.deactivated_at IS NULL AND w.suspended_at IS NULL";
const SQL_REL_UP: &str = "UPDATE files SET upload_started_at = NULL, upload_lease = NULL WHERE id = $1 AND upload_lease = $2 AND uploaded_at IS NULL";
const SQL_HB_UP: &str = "UPDATE files SET upload_started_at = now() WHERE id = $1 AND upload_lease = $2 AND uploaded_at IS NULL RETURNING 1";
const SQL_CAN_GC: &str =
    "DELETE FROM deleted_storage_objects WHERE id = $1 AND completed_at IS NULL";

macro_rules! qb { ($q:expr $(, $b:expr)*) => { $q$(.bind($b))* }; }
macro_rules! qx { ($e:expr, $s:expr $(, $b:expr)*) => { sqlx::query($s)$(.bind($b))*.execute($e).await }; }
macro_rules! qo { ($e:expr, $s:expr $(, $b:expr)*) => { sqlx::query($s)$(.bind($b))*.fetch_optional($e).await }; }
macro_rules! qa { ($e:expr, $s:expr $(, $b:expr)*) => { sqlx::query($s)$(.bind($b))*.fetch_all($e).await }; }
macro_rules! qs1 { ($e:expr, $s:expr $(, $b:expr)*) => { sqlx::query_scalar($s)$(.bind($b))*.fetch_one($e).await }; }
macro_rules! qso { ($e:expr, $s:expr $(, $b:expr)*) => { sqlx::query_scalar($s)$(.bind($b))*.fetch_optional($e).await }; }
macro_rules! err_if { ($($c:expr => $e:expr);+ $(;)?) => { $(if $c { return Err($e); })+ }; }
macro_rules! fns {
    ($($(#[$m:meta])* $v:vis fn $n:ident($($a:ident : $t:ty),* $(,)?) $(-> $r:ty)? => $b:expr;)+) => {
        $($(#[$m])* $v fn $n($($a: $t),*) $(-> $r)? { $b })+
    };
}
macro_rules! afns {
    ($($(#[$m:meta])* $v:vis async fn $n:ident($($a:ident : $t:ty),* $(,)?) $(-> $r:ty)? => $b:expr;)+) => {
        $($(#[$m])* $v async fn $n($($a: $t),*) $(-> $r)? { $b })+
    };
}
macro_rules! from_row {
    ($r:expr => $ty:ident { $($f:ident $(: $col:expr)?),* $(; $($ef:ident = $ev:expr),*)? }) => {
        $ty { $($f: from_row!(@g $r, $f $(, $col)?),)* $($($ef: $ev,)*)? }
    };
    (@g $r:expr, $f:ident) => { $r.get(stringify!($f)) };
    (@g $r:expr, $f:ident, $col:expr) => { $r.get($col) };
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FileStorageLocation {
    pub backend: Option<String>,
    pub endpoint: Option<String>,
    pub bucket: Option<String>,
}

#[derive(Debug, Clone)]
#[allow(dead_code)]
pub struct StoredFile {
    pub id: Uuid,
    pub workspace_id: Uuid,
    pub uploader_id: Uuid,
    pub object_key: String,
    pub name: String,
    pub mime: String,
    pub size: i64,
    pub checksum: String,
    pub uploaded_at: Option<UtcDt>,
    pub presign_expires_at: UtcDt,
    pub upload_started_at: Option<UtcDt>,
    pub upload_lease: Option<Uuid>,
    pub superseded_object_key: Option<String>,
    pub storage_location: FileStorageLocation,
}

#[derive(Debug, Clone)]
pub struct InstantReusedFile {
    pub file: StoredFile,
    pub width: Option<i32>,
    pub height: Option<i32>,
    pub thumbhash: Option<String>,
    pub has_thumbnail: bool,
}

#[derive(Debug, Clone)]
pub enum DirectCompleteFile {
    Pending(StoredFile),
    AlreadyCompleted {
        file: StoredFile,
        width: Option<i32>,
        height: Option<i32>,
        thumbhash: Option<String>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImageMetadata {
    pub width: i32,
    pub height: i32,
    pub thumbhash: Option<String>,
}

#[derive(Debug, Clone)]
pub struct RasterImageAnalysis {
    pub width: i32,
    pub height: i32,
    pub thumbhash: Option<String>,
    pub thumbnail_bytes: Vec<u8>,
    pub thumbnail_mime: &'static str,
}

impl RasterImageAnalysis {
    pub fn metadata(&self) -> ImageMetadata {
        img_meta(self.width, self.height, self.thumbhash.clone())
    }
}

#[derive(Debug, Default, Clone)]
pub struct WorkspaceFileFilter {
    pub channel_id: Option<Uuid>,
    pub uploader_id: Option<Uuid>,
    pub query: Option<String>,
    pub limit: Option<i64>,
    pub offset: Option<i64>,
    pub cursor_created_at: Option<UtcDt>,
    pub cursor_id: Option<Uuid>,
}

const MAX_HEADER_PROBE_BYTES: usize = 256 * 1024;
const MAX_RASTER_DECODE_PIXELS: u64 = 36_000_000;
const MAX_RASTER_DECODED_BYTES: u64 = 64 * 1024 * 1024;
const MAX_RASTER_WORKING_BYTES: u64 = 96 * 1024 * 1024;
const MAX_PROCESS_RASTER_MEMORY_BYTES: u64 = 192 * 1024 * 1024;
const MAX_RASTER_METADATA_BYTES: usize = 2 * 1024 * 1024;
const MAX_WEBP_METADATA_CHUNK_BYTES: usize = 512 * 1024;
const MAX_WEBP_RIFF_CHUNKS: usize = 2048;

static RASTER_MEMORY_USED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

struct RasterMemoryGuard(u64);
impl RasterMemoryGuard {
    /// Atomically extends an existing reservation up to `target_total` bytes without
    /// releasing or double-counting the already-held slice.
    fn try_grow(&mut self, target_total: u64) -> bool {
        if target_total <= self.0 {
            return true;
        }
        let delta = target_total - self.0;
        let Some(extra) = try_reserve_raster_memory(delta) else {
            return false;
        };
        std::mem::forget(extra);
        self.0 = target_total;
        true
    }
}
impl Drop for RasterMemoryGuard {
    fn drop(&mut self) {
        use std::sync::atomic::Ordering;
        let mut cur = RASTER_MEMORY_USED.load(Ordering::Acquire);
        loop {
            let next = cur.saturating_sub(self.0);
            match RASTER_MEMORY_USED.compare_exchange_weak(
                cur,
                next,
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(_) => break,
                Err(actual) => cur = actual,
            }
        }
    }
}

fn try_reserve_raster_memory(bytes: u64) -> Option<RasterMemoryGuard> {
    use std::sync::atomic::Ordering;
    if bytes == 0 || bytes > MAX_PROCESS_RASTER_MEMORY_BYTES {
        return None;
    }
    let mut cur = RASTER_MEMORY_USED.load(Ordering::Acquire);
    loop {
        let next = cur.checked_add(bytes)?;
        if next > MAX_PROCESS_RASTER_MEMORY_BYTES {
            return None;
        }
        match RASTER_MEMORY_USED.compare_exchange_weak(
            cur,
            next,
            Ordering::AcqRel,
            Ordering::Acquire,
        ) {
            Ok(_) => return Some(RasterMemoryGuard(bytes)),
            Err(actual) => cur = actual,
        }
    }
}

/// Rejects ASCII/Unicode control characters, bidi override/isolate controls, zero-width
/// format characters, invisible fillers, and Unicode tag characters that can spoof extensions
/// or create client/server filename normalization mismatches (X-53b932b6c7).
fn is_unsafe_filename_char(c: char) -> bool {
    c.is_control()
        || matches!(
            c,
            '\u{00AD}'
                | '\u{034F}'
                | '\u{061C}'
                | '\u{115F}'..='\u{1160}'
                | '\u{17B4}'..='\u{17B5}'
                | '\u{180E}'
                | '\u{200B}'..='\u{200F}'
                | '\u{202A}'..='\u{202E}'
                | '\u{2060}'..='\u{206F}'
                | '\u{3164}'
                | '\u{FEFF}'
                | '\u{FFA0}'
                | '\u{FFF0}'..='\u{FFFF}'
                | '\u{E0000}'..='\u{E007F}'
        )
}

/// Inspects WebP RIFF container headers (`VP8X`, `VP8L`, `VP8 `) directly without invoking
/// the full WebP decoder so oversized/crafted WebP frames fail closed before allocation (C-1-p001).
fn parse_webp_header_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    if bytes.len() < 25 || &bytes[0..4] != b"RIFF" || &bytes[8..12] != b"WEBP" {
        return None;
    }
    match &bytes[12..16] {
        b"VP8X" if bytes.len() >= 30 => {
            let w = 1u32
                + (u32::from(bytes[24])
                    | (u32::from(bytes[25]) << 8)
                    | (u32::from(bytes[26]) << 16));
            let h = 1u32
                + (u32::from(bytes[27])
                    | (u32::from(bytes[28]) << 8)
                    | (u32::from(bytes[29]) << 16));
            (w > 0 && h > 0).then_some((w, h))
        }
        b"VP8L" if bytes.len() >= 25 && bytes[20] == 0x2f => {
            let bits = u32::from_le_bytes([bytes[21], bytes[22], bytes[23], bytes[24]]);
            let w = (bits & 0x3fff) + 1;
            let h = ((bits >> 14) & 0x3fff) + 1;
            Some((w, h))
        }
        b"VP8 "
            if bytes.len() >= 30
                && (bytes[20] & 0x01) == 0
                && bytes[23] == 0x9d
                && bytes[24] == 0x01
                && bytes[25] == 0x2a =>
        {
            let w = u32::from(u16::from_le_bytes([bytes[26], bytes[27]]) & 0x3fff);
            let h = u32::from(u16::from_le_bytes([bytes[28], bytes[29]]) & 0x3fff);
            (w > 0 && h > 0).then_some((w, h))
        }
        _ => None,
    }
}

fn is_webp_magic(bytes: &[u8]) -> bool {
    bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP"
}

struct WebpContainerInfo {
    width: u32,
    height: u32,
    orientation: Option<image::metadata::Orientation>,
    is_animated: bool,
    has_alpha: bool,
    is_lossless: bool,
    has_lossless_alpha: bool,
    /// Payload size (bytes) of the lossy `VP8 ` bitstream decoded by `WebPDecoder::read_image`
    /// (top-level `VP8 ` or animated frame-0 `ANMF` `VP8 ` sub-chunk; `0` for `VP8L`).
    vp8_chunk_bytes: u64,
    /// Peak simultaneous working memory (bytes) held by `image-webp 0.2.5::LosslessDecoder`
    /// for transform subimages (`PredictorTransform`/`ColorTransform`) and meta-Huffman tables
    /// (`entropy_image` + up to 512 Huffman groups) during frame-0 / top-level `VP8L` or lossless
    /// `ALPH` decoding.
    vp8l_extra_bytes: u64,
}

/// Estimates simultaneous internal working buffers allocated by `image-webp 0.2.5`
/// during `WebPDecoder::read_image` (alongside the caller's output `buf`).
fn webp_decoder_extra_bytes(info: &WebpContainerInfo, px: u64) -> u64 {
    let pixel_extra = if info.is_animated {
        if info.is_lossless {
            // Animated frame 0 `ANMF(VP8L)`: `rgba_frame` (4*px) coexists with `LosslessDecoder`
            // (`vp8l_extra_bytes`) during decode, and then with `canvas` (4*px) during composite.
            px.saturating_mul(4)
                .saturating_add(px.saturating_mul(4).max(info.vp8l_extra_bytes))
        } else if info.has_lossless_alpha {
            // Animated frame 0 `ANMF(lossless ALPH + VP8)`: `rgba_frame` + `canvas` + ALPH/VP8
            // buffers + `LosslessDecoder` transforms/meta-Huffman tables.
            px.saturating_mul(13).saturating_add(info.vp8l_extra_bytes)
        } else {
            // Animated frame 0 `ANMF(VP8 / uncompressed ALPH + VP8)`.
            px.saturating_mul(10)
        }
    } else if info.is_lossless {
        // Non-animated VP8L without alpha allocates an internal `4 * px` RGBA decode buffer;
        // both opaque and transparent hold `LosslessDecoder` transforms + meta-Huffman tables.
        let opaque_rgba = if info.has_alpha {
            0
        } else {
            px.saturating_mul(4)
        };
        opaque_rgba.saturating_add(info.vp8l_extra_bytes)
    } else if info.has_alpha && info.has_lossless_alpha {
        // Non-animated VP8 with lossless ALPH: YUV planes (~2 * px) + lossless alpha (4 * px)
        // + green (1 * px) + `LosslessDecoder` transforms + meta-Huffman tables.
        px.saturating_mul(7).saturating_add(info.vp8l_extra_bytes)
    } else {
        // Non-animated VP8 with uncompressed ALPH or opaque VP8: YUV planes + optional alpha plane.
        px.saturating_mul(3)
    };
    // `image-webp 0.2.5::Vp8Decoder::init_partitions` reads the entire remaining `VP8 ` chunk
    // payload via `std::io::Take::read_to_end(&mut buf)` and simultaneously allocates a second
    // copy `chunks: Vec<[u8; 4]>` before dropping `buf`. Because `default_read_to_end` probes
    // `PROBE_SIZE = 32` bytes before EOF and doubles `buf`'s power-of-two capacity whenever
    // `capacity - len < 32`, add a 4 KiB probe margin before `next_power_of_two()` so payloads
    // near a power-of-two boundary (e.g. `32 MiB - 16 B` or `32 MiB`) accurately budget the
    // doubled `64 MiB` `buf` alongside the `32 MiB` `chunks` allocation.
    let vp8_partition_extra = if info.vp8_chunk_bytes > 0 {
        let buf_cap = info
            .vp8_chunk_bytes
            .saturating_add(4096)
            .checked_next_power_of_two()
            .unwrap_or(u64::MAX);
        buf_cap.saturating_add(info.vp8_chunk_bytes)
    } else {
        0
    };
    pixel_extra.saturating_add(vp8_partition_extra)
}

fn parse_exif_orientation_slice(exif: &[u8]) -> Option<image::metadata::Orientation> {
    use image::metadata::Orientation;
    Orientation::from_exif_chunk(exif).or_else(|| {
        exif.strip_prefix(b"Exif\0\0")
            .and_then(Orientation::from_exif_chunk)
    })
}

const MAX_VP8L_HUFFMAN_GROUPS: u32 = 512;
const MAX_VP8L_ENTROPY_PIXELS: usize = 262_144;

const VP8L_CODE_LENGTH_CODES: usize = 19;
const VP8L_CODE_LENGTH_ORDER: [usize; VP8L_CODE_LENGTH_CODES] = [
    17, 18, 0, 1, 2, 3, 4, 5, 16, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15,
];
const VP8L_ALPHABET_SIZE: [u16; 5] = [256 + 24, 256, 256, 256, 40];
#[rustfmt::skip]
const VP8L_DISTANCE_MAP: [(i8, i8); 120] = [
    (0, 1),  (1, 0),  (1, 1),  (-1, 1), (0, 2),  (2, 0),  (1, 2),  (-1, 2),
    (2, 1),  (-2, 1), (2, 2),  (-2, 2), (0, 3),  (3, 0),  (1, 3),  (-1, 3),
    (3, 1),  (-3, 1), (2, 3),  (-2, 3), (3, 2),  (-3, 2), (0, 4),  (4, 0),
    (1, 4),  (-1, 4), (4, 1),  (-4, 1), (3, 3),  (-3, 3), (2, 4),  (-2, 4),
    (4, 2),  (-4, 2), (0, 5),  (3, 4),  (-3, 4), (4, 3),  (-4, 3), (5, 0),
    (1, 5),  (-1, 5), (5, 1),  (-5, 1), (2, 5),  (-2, 5), (5, 2),  (-5, 2),
    (4, 4),  (-4, 4), (3, 5),  (-3, 5), (5, 3),  (-5, 3), (0, 6),  (6, 0),
    (1, 6),  (-1, 6), (6, 1),  (-6, 1), (2, 6),  (-2, 6), (6, 2),  (-6, 2),
    (4, 5),  (-4, 5), (5, 4),  (-5, 4), (3, 6),  (-3, 6), (6, 3),  (-6, 3),
    (0, 7),  (7, 0),  (1, 7),  (-1, 7), (5, 5),  (-5, 5), (7, 1),  (-7, 1),
    (4, 6),  (-4, 6), (6, 4),  (-6, 4), (2, 7),  (-2, 7), (7, 2),  (-7, 2),
    (3, 7),  (-3, 7), (7, 3),  (-7, 3), (5, 6),  (-5, 6), (6, 5),  (-6, 5),
    (8, 0),  (4, 7),  (-4, 7), (7, 4),  (-7, 4), (8, 1),  (8, 2),  (6, 6),
    (-6, 6), (8, 3),  (5, 7),  (-5, 7), (7, 5),  (-7, 5), (8, 4),  (6, 7),
    (-6, 7), (7, 6),  (-7, 6), (8, 5),  (7, 7),  (-7, 7), (8, 6),  (8, 7),
];

struct Vp8lBitReader<'a> {
    data: &'a [u8],
    pos: usize,
    buf: u64,
    nbits: u8,
}

impl<'a> Vp8lBitReader<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self {
            data,
            pos: 0,
            buf: 0,
            nbits: 0,
        }
    }

    fn fill(&mut self) {
        while self.pos < self.data.len() && self.nbits <= 56 {
            self.buf |= u64::from(self.data[self.pos]) << self.nbits;
            self.nbits += 8;
            self.pos += 1;
        }
    }

    fn peek(&self, n: u8) -> u64 {
        if n == 0 {
            0
        } else {
            self.buf & ((1u64 << n) - 1)
        }
    }

    fn consume(&mut self, n: u8) -> Option<()> {
        if self.nbits < n {
            return None;
        }
        self.buf >>= n;
        self.nbits -= n;
        Some(())
    }

    fn read_bits(&mut self, n: u8) -> Option<u32> {
        if n == 0 {
            return Some(0);
        }
        if self.nbits < n {
            self.fill();
        }
        let val = self.peek(n) as u32;
        self.consume(n)?;
        Some(val)
    }
}

enum Vp8lHuffman {
    Single(u16),
    Tree {
        table_mask: u16,
        primary_table: Vec<u16>,
        secondary_table: Vec<u16>,
    },
}

impl Vp8lHuffman {
    const MAX_CODE_LEN: usize = 15;
    const MAX_TABLE_BITS: u8 = 10;

    fn next_codeword(mut cw: u16, table_size: u16) -> u16 {
        if cw == table_size - 1 {
            return cw;
        }
        let adv = (u16::BITS - 1) - (cw ^ (table_size - 1)).leading_zeros();
        let bit = 1u16 << adv;
        cw &= bit - 1;
        cw |= bit;
        cw
    }

    fn build_two(zero: u16, one: u16) -> Self {
        Self::Tree {
            table_mask: 1,
            primary_table: vec![(1 << 12) | zero, (1 << 12) | one],
            secondary_table: Vec::new(),
        }
    }

    fn build_implicit(code_lengths: &[u16]) -> Option<Self> {
        let mut num_symbols = 0usize;
        let mut histogram = [0usize; Self::MAX_CODE_LEN + 1];
        for &len in code_lengths {
            let l = usize::from(len);
            if l > Self::MAX_CODE_LEN {
                return None;
            }
            histogram[l] += 1;
            if l != 0 {
                num_symbols += 1;
            }
        }
        if num_symbols == 0 {
            return None;
        }
        if num_symbols == 1 {
            let sym = code_lengths.iter().position(|&x| x != 0)? as u16;
            return Some(Self::Single(sym));
        }

        let mut max_length = Self::MAX_CODE_LEN;
        while max_length > 1 && histogram[max_length] == 0 {
            max_length -= 1;
        }

        let mut offsets = [0usize; 16];
        let mut codespace_used = 0usize;
        offsets[1] = histogram[0];
        for i in 1..max_length {
            offsets[i + 1] = offsets[i] + histogram[i];
            codespace_used = (codespace_used << 1) + histogram[i];
        }
        codespace_used = (codespace_used << 1) + histogram[max_length];
        if codespace_used != (1usize << max_length) {
            return None;
        }

        let table_bits = (max_length as u16).min(u16::from(Self::MAX_TABLE_BITS));
        let table_size = 1usize << table_bits;
        let table_mask = (table_size - 1) as u16;
        let mut primary_table = vec![0u16; table_size];

        let mut next_index = offsets;
        let mut sorted_symbols = vec![0u16; code_lengths.len()];
        for (symbol, &length) in code_lengths.iter().enumerate() {
            let l = usize::from(length);
            sorted_symbols[next_index[l]] = symbol as u16;
            next_index[l] += 1;
        }

        let mut codeword = 0u16;
        let mut i = histogram[0];
        let primary_table_bits = primary_table.len().ilog2() as usize;
        let primary_table_mask = ((1usize << primary_table_bits) - 1) as u16;
        for (length, &count) in histogram
            .iter()
            .enumerate()
            .take(primary_table_bits + 1)
            .skip(1)
        {
            let current_table_end = 1usize << length;
            for _ in 0..count {
                let symbol = sorted_symbols[i];
                i += 1;
                primary_table[usize::from(codeword)] = ((length as u16) << 12) | symbol;
                codeword = Self::next_codeword(codeword, current_table_end as u16);
            }
            if length < primary_table_bits {
                primary_table.copy_within(0..current_table_end, current_table_end);
            }
        }

        let mut secondary_table = Vec::new();
        if max_length > primary_table_bits {
            let mut subtable_start = 0usize;
            let mut subtable_prefix = !0u16;
            for (length, &count) in histogram
                .iter()
                .enumerate()
                .take(max_length + 1)
                .skip(primary_table_bits + 1)
            {
                let subtable_size = 1usize << (length - primary_table_bits);
                for _ in 0..count {
                    if codeword & primary_table_mask != subtable_prefix {
                        subtable_prefix = codeword & primary_table_mask;
                        subtable_start = secondary_table.len();
                        if subtable_start.checked_add(subtable_size)? > 4096 {
                            return None;
                        }
                        primary_table[usize::from(subtable_prefix)] =
                            ((length as u16) << 12) | (subtable_start as u16);
                        secondary_table.resize(subtable_start + subtable_size, 0);
                    }
                    let symbol = sorted_symbols[i];
                    i += 1;
                    let idx = subtable_start + usize::from(codeword >> primary_table_bits);
                    *secondary_table.get_mut(idx)? = (symbol << 4) | (length as u16);
                    codeword = Self::next_codeword(codeword, 1u16 << length);
                }
                if length < max_length && codeword & primary_table_mask == subtable_prefix {
                    if secondary_table
                        .len()
                        .checked_add(secondary_table.len() - subtable_start)?
                        > 4096
                    {
                        return None;
                    }
                    secondary_table.extend_from_within(subtable_start..);
                    primary_table[usize::from(subtable_prefix)] =
                        (((length + 1) as u16) << 12) | (subtable_start as u16);
                }
            }
        }

        Some(Self::Tree {
            table_mask,
            primary_table,
            secondary_table,
        })
    }

    fn is_single(&self) -> bool {
        matches!(self, Self::Single(_))
    }

    fn read_symbol(&self, br: &mut Vp8lBitReader<'_>) -> Option<u16> {
        match self {
            Self::Single(s) => Some(*s),
            Self::Tree {
                table_mask,
                primary_table,
                secondary_table,
            } => {
                if br.nbits < 15 {
                    br.fill();
                }
                let v = br.buf as u16;
                let entry = primary_table[usize::from(v & *table_mask)];
                let len = entry >> 12;
                if len <= u16::from(Self::MAX_TABLE_BITS) {
                    br.consume(len as u8)?;
                    return Some(entry & 0x0fff);
                }
                let mask = (1usize << (len - u16::from(Self::MAX_TABLE_BITS))) - 1;
                let sec_idx =
                    usize::from(entry & 0x0fff) + (usize::from(v >> Self::MAX_TABLE_BITS) & mask);
                let sec = *secondary_table.get(sec_idx)?;
                br.consume((sec & 0x0f) as u8)?;
                Some(sec >> 4)
            }
        }
    }
}

fn vp8l_subsample_size(size: u16, bits: u8) -> u16 {
    ((u32::from(size) + (1u32 << bits) - 1) >> bits) as u16
}

fn vp8l_read_color_cache_bits(br: &mut Vp8lBitReader<'_>) -> Option<Option<u8>> {
    if br.read_bits(1)? == 1 {
        let bits = br.read_bits(4)? as u8;
        if !(1..=11).contains(&bits) {
            return None;
        }
        Some(Some(bits))
    } else {
        Some(None)
    }
}

fn vp8l_read_huffman_code(br: &mut Vp8lBitReader<'_>, alphabet_size: u16) -> Option<Vp8lHuffman> {
    if br.read_bits(1)? == 1 {
        let num_symbols = br.read_bits(1)? + 1;
        let is_first_8bits = br.read_bits(1)? as u8;
        let sym0 = br.read_bits(1 + 7 * is_first_8bits)? as u16;
        if sym0 >= alphabet_size {
            return None;
        }
        if num_symbols == 1 {
            Some(Vp8lHuffman::Single(sym0))
        } else {
            let sym1 = br.read_bits(8)? as u16;
            if sym1 >= alphabet_size {
                return None;
            }
            Some(Vp8lHuffman::build_two(sym0, sym1))
        }
    } else {
        let mut cl_lens = [0u16; VP8L_CODE_LENGTH_CODES];
        let num_cl = 4 + br.read_bits(4)? as usize;
        if num_cl > VP8L_CODE_LENGTH_CODES {
            return None;
        }
        for &idx in VP8L_CODE_LENGTH_ORDER.iter().take(num_cl) {
            cl_lens[idx] = br.read_bits(3)? as u16;
        }
        let table = Vp8lHuffman::build_implicit(&cl_lens)?;
        let mut max_symbol = if br.read_bits(1)? == 1 {
            let len_nbits = (2 + 2 * br.read_bits(3)?) as u8;
            let max_minus_two = br.read_bits(len_nbits)? as u16;
            if alphabet_size < 2 || max_minus_two > alphabet_size - 2 {
                return None;
            }
            2 + max_minus_two
        } else {
            alphabet_size
        };
        let mut code_lengths = vec![0u16; usize::from(alphabet_size)];
        let mut prev_len = 8u16;
        let mut symbol = 0u16;
        while symbol < alphabet_size {
            if max_symbol == 0 {
                break;
            }
            max_symbol -= 1;
            let cl = table.read_symbol(br)?;
            if cl < 16 {
                code_lengths[usize::from(symbol)] = cl;
                symbol += 1;
                if cl != 0 {
                    prev_len = cl;
                }
            } else {
                let (extra_bits, offset, val) = match cl {
                    16 => (2u8, 3u16, prev_len),
                    17 => (3u8, 3u16, 0u16),
                    18 => (7u8, 11u16, 0u16),
                    _ => return None,
                };
                let repeat = br.read_bits(extra_bits)? as u16 + offset;
                if symbol.checked_add(repeat)? > alphabet_size {
                    return None;
                }
                for _ in 0..repeat {
                    code_lengths[usize::from(symbol)] = val;
                    symbol += 1;
                }
            }
        }
        Vp8lHuffman::build_implicit(&code_lengths)
    }
}

fn vp8l_get_copy_distance(br: &mut Vp8lBitReader<'_>, prefix_code: u16) -> Option<usize> {
    if prefix_code < 4 {
        return Some(usize::from(prefix_code + 1));
    }
    let extra_bits = ((prefix_code - 2) >> 1) as u8;
    if extra_bits > 24 {
        return None;
    }
    let offset = (2usize + usize::from(prefix_code & 1)) << extra_bits;
    let bits = br.read_bits(extra_bits)? as usize;
    offset.checked_add(bits)?.checked_add(1)
}

fn vp8l_plane_code_to_distance(xsize: u16, plane_code: usize) -> usize {
    if plane_code > 120 {
        plane_code - 120
    } else if plane_code == 0 {
        1
    } else {
        let (dx, dy) = VP8L_DISTANCE_MAP[plane_code - 1];
        let dist = i32::from(dx) + i32::from(dy) * i32::from(xsize);
        if dist < 1 { 1 } else { dist as usize }
    }
}

/// Decodes a non-ARGB VP8L sub-image (`read_meta = false`). When `out_pixels` is `Some`,
/// writes decoded `[r, g, b, a]` pixels (for the meta-Huffman entropy image); when `None`,
/// advances the bit reader through transform sub-images with zero pixel buffer allocation.
fn vp8l_decode_subimage_bounded(
    br: &mut Vp8lBitReader<'_>,
    width: u16,
    height: u16,
    mut out_pixels: Option<&mut [[u8; 4]]>,
) -> Option<()> {
    let num_values = usize::from(width).checked_mul(usize::from(height))?;
    if let Some(ref out) = out_pixels
        && out.len() != num_values
    {
        return None;
    }
    let cc_bits = vp8l_read_color_cache_bits(br)?;
    let mut color_cache = match (cc_bits, out_pixels.is_some()) {
        (Some(bits), true) => Some((bits, vec![[0u8; 4]; 1usize << bits])),
        _ => None,
    };
    let mut trees = Vec::with_capacity(5);
    for (j, &base_sz) in VP8L_ALPHABET_SIZE.iter().enumerate() {
        let mut sz = base_sz;
        if j == 0
            && let Some(bits) = cc_bits
        {
            sz = sz.checked_add(1u16 << bits)?;
        }
        trees.push(vp8l_read_huffman_code(br, sz)?);
    }

    let cc_insert = |cc: &mut Option<(u8, Vec<[u8; 4]>)>, px: [u8; 4]| {
        if let Some((bits, table)) = cc.as_mut() {
            let [r, g, b, a] = px;
            let argb =
                (u32::from(a) << 24) | (u32::from(r) << 16) | (u32::from(g) << 8) | u32::from(b);
            let idx = (0x1e35_a7bdu32.wrapping_mul(argb)) >> (32 - *bits);
            table[idx as usize] = px;
        }
    };

    // Single-node fast path (matching `image-webp` lossless decoder).
    if trees[..4].iter().all(Vp8lHuffman::is_single) {
        let code = trees[0].read_symbol(br)?;
        if code < 256 {
            let r = trees[1].read_symbol(br)? as u8;
            let b = trees[2].read_symbol(br)? as u8;
            let a = trees[3].read_symbol(br)? as u8;
            let val = [r, code as u8, b, a];
            if let Some(out) = out_pixels.as_mut() {
                out.fill(val);
            }
            return Some(());
        }
    }

    let mut index = 0usize;
    while index < num_values {
        let code = trees[0].read_symbol(br)?;
        if code < 256 {
            let g = code as u8;
            let r = trees[1].read_symbol(br)? as u8;
            let b = trees[2].read_symbol(br)? as u8;
            let a = trees[3].read_symbol(br)? as u8;
            let px = [r, g, b, a];
            if let Some(out) = out_pixels.as_mut() {
                out[index] = px;
                cc_insert(&mut color_cache, px);
            }
            index += 1;
        } else if code < 280 {
            let length = vp8l_get_copy_distance(br, code - 256)?;
            let dist_sym = trees[4].read_symbol(br)?;
            let dist_code = vp8l_get_copy_distance(br, dist_sym)?;
            let dist = vp8l_plane_code_to_distance(width, dist_code);
            if dist == 0 || index < dist || num_values - index < length {
                return None;
            }
            if let Some(out) = out_pixels.as_mut() {
                for _ in 0..length {
                    let px = out[index - dist];
                    out[index] = px;
                    cc_insert(&mut color_cache, px);
                    index += 1;
                }
            } else {
                index += length;
            }
        } else {
            let bits = cc_bits?;
            let cc_idx = usize::from(code - 280);
            if cc_idx >= (1usize << bits) {
                return None;
            }
            if let Some(out) = out_pixels.as_mut() {
                let (_, table) = color_cache.as_ref()?;
                out[index] = table[cc_idx];
            }
            index += 1;
        }
    }
    Some(())
}

/// Minimal RFC 6386 VP8 boolean arithmetic reader used exclusively to parse the frame header
/// up to `log2_num_partitions` so crafted VP8 chunks with forged 24-bit partition sizes
/// fail closed before `image-webp::Vp8Decoder::init_partitions` allocates unbounded buffers (C-1-p001).
struct Vp8BoolReader<'a> {
    data: &'a [u8],
    pos: usize,
    value: u64,
    range: u32,
    bit_count: i32,
    trailing_zero_used: bool,
}

impl<'a> Vp8BoolReader<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self {
            data,
            pos: 0,
            value: 0,
            range: 255,
            bit_count: -8,
            trailing_zero_used: false,
        }
    }

    fn read_bool(&mut self, prob: u8) -> Option<bool> {
        while self.bit_count < 0 {
            if self.pos < self.data.len() {
                self.value = (self.value << 8) | u64::from(self.data[self.pos]);
                self.pos += 1;
                self.bit_count += 8;
            } else if !self.trailing_zero_used {
                self.trailing_zero_used = true;
                self.value <<= 8;
                self.bit_count += 8;
            } else {
                return None;
            }
        }
        let split = 1u32 + (((self.range - 1) * u32::from(prob)) >> 8);
        let bigsplit = u64::from(split) << self.bit_count;
        let bit = if let Some(nv) = self.value.checked_sub(bigsplit) {
            self.range -= split;
            self.value = nv;
            true
        } else {
            self.range = split;
            false
        };
        let shift = self.range.leading_zeros().saturating_sub(24);
        self.range <<= shift;
        self.bit_count -= shift as i32;
        Some(bit)
    }

    fn read_flag(&mut self) -> Option<bool> {
        self.read_bool(128)
    }

    fn read_literal(&mut self, n: u8) -> Option<u8> {
        let mut v = 0u8;
        for _ in 0..n {
            v = (v << 1) | u8::from(self.read_flag()?);
        }
        Some(v)
    }

    fn skip_optional_signed(&mut self, n: u8) -> Option<()> {
        if self.read_flag()? {
            let _ = self.read_literal(n)?;
            let _ = self.read_flag()?;
        }
        Some(())
    }
}

/// Validates a VP8 lossy frame chunk header matches exact `(expected_w, expected_h)` and, when
/// `require_complete` is true, verifies that both `first_partition_size` and all declared
/// multi-partition sizes (`init_partitions`) fit strictly within `data.len()` (C-1-p001).
fn validate_vp8_frame_header(
    data: &[u8],
    expected_w: u32,
    expected_h: u32,
    require_complete: bool,
) -> bool {
    if data.len() < 10 {
        return false;
    }
    if (data[0] & 0x01) != 0 || data[3] != 0x9d || data[4] != 0x01 || data[5] != 0x2a {
        return false;
    }
    let w = u32::from(u16::from_le_bytes([data[6], data[7]]) & 0x3fff);
    let h = u32::from(u16::from_le_bytes([data[8], data[9]]) & 0x3fff);
    if w == 0 || h == 0 || w != expected_w || h != expected_h {
        return false;
    }
    if !require_complete {
        return true;
    }
    let tag = u32::from(data[0]) | (u32::from(data[1]) << 8) | (u32::from(data[2]) << 16);
    let first_part_size = (tag >> 5) as usize;
    let Some(first_part_end) = 10usize.checked_add(first_part_size) else {
        return false;
    };
    if first_part_end > data.len() {
        return false;
    }
    let mut br = Vp8BoolReader::new(&data[10..first_part_end]);
    let (Some(color_space), Some(_pixel_type)) = (br.read_literal(1), br.read_literal(1)) else {
        return false;
    };
    if color_space != 0 {
        return false;
    }
    let Some(segments_enabled) = br.read_flag() else {
        return false;
    };
    if segments_enabled {
        let (Some(update_map), Some(update_feature_data)) = (br.read_flag(), br.read_flag()) else {
            return false;
        };
        if update_feature_data {
            if br.read_flag().is_none() {
                return false;
            }
            for _ in 0..4 {
                if br.skip_optional_signed(7).is_none() {
                    return false;
                }
            }
            for _ in 0..4 {
                if br.skip_optional_signed(6).is_none() {
                    return false;
                }
            }
        }
        if update_map {
            for _ in 0..3 {
                let Some(upd) = br.read_flag() else {
                    return false;
                };
                if upd && br.read_literal(8).is_none() {
                    return false;
                }
            }
        }
    }
    if br.read_flag().is_none() || br.read_literal(6).is_none() || br.read_literal(3).is_none() {
        return false;
    }
    let Some(lf_adj_enabled) = br.read_flag() else {
        return false;
    };
    if lf_adj_enabled {
        let Some(delta_update) = br.read_flag() else {
            return false;
        };
        if delta_update {
            for _ in 0..8 {
                if br.skip_optional_signed(6).is_none() {
                    return false;
                }
            }
        }
    }
    let Some(log2_parts) = br.read_literal(2) else {
        return false;
    };
    let num_partitions = 1usize << log2_parts;
    if num_partitions > 1 {
        let rest = &data[first_part_end..];
        let sizes_bytes = 3 * (num_partitions - 1);
        if rest.len() < sizes_bytes {
            return false;
        }
        let mut total_part_bytes = sizes_bytes;
        for s in rest[..sizes_bytes].as_chunks::<3>().0 {
            let p_sz =
                (u32::from(s[0]) | (u32::from(s[1]) << 8) | (u32::from(s[2]) << 16)) as usize;
            let Some(next_total) = total_part_bytes.checked_add(p_sz) else {
                return false;
            };
            if next_total > rest.len() {
                return false;
            }
            total_part_bytes = next_total;
        }
    }
    true
}

/// Validates a VP8L lossless frame chunk header matches exact `(expected_w, expected_h)`.
fn validate_vp8l_frame_header(data: &[u8], expected_w: u32, expected_h: u32) -> bool {
    if data.len() < 5 || data[0] != 0x2f {
        return false;
    }
    let bits = u32::from_le_bytes([data[1], data[2], data[3], data[4]]);
    let version = bits >> 29;
    let w = (bits & 0x3fff) + 1;
    let h = ((bits >> 14) & 0x3fff) + 1;
    version == 0 && w == expected_w && h == expected_h
}

/// Bounded pre-parser for VP8L lossless bitstreams (including lossless `ALPH` chunks).
/// Verifies transforms, color cache, and the meta-Huffman entropy image so crafted payloads
/// declaring up to 65,536 Huffman groups (~660 MiB allocation in `image-webp`) fail closed
/// before decoding begins (C-1-p001). Returns the estimated peak simultaneous extra working
/// memory (bytes) held by `image-webp::LosslessDecoder` (`transform_bytes` for Predictor/Color
/// subimages + `max(6 * entropy_px + 32 KiB, 2 * entropy_px + num_huff_groups * 32 KiB)`).
fn validate_vp8l_bitstream_bounded(
    data: &[u8],
    expected_w: u32,
    expected_h: u32,
    implicit_dims: bool,
) -> Option<u64> {
    let w16 = u16::try_from(expected_w).ok()?;
    let h16 = u16::try_from(expected_h).ok()?;
    if w16 == 0 || h16 == 0 {
        return None;
    }
    let mut br = Vp8lBitReader::new(data);
    if !implicit_dims {
        let sig = br.read_bits(8)?;
        if sig != 0x2f {
            return None;
        }
        let bw = br.read_bits(14)?;
        let bh = br.read_bits(14)?;
        let _alpha = br.read_bits(1)?;
        let ver = br.read_bits(3)?;
        if ver != 0 || bw + 1 != expected_w || bh + 1 != expected_h {
            return None;
        }
    }

    let mut xsize = w16;
    let mut seen_transforms = [false; 4];
    let mut transform_bytes: u64 = 0;
    loop {
        let has_transform = br.read_bits(1)?;
        if has_transform == 0 {
            break;
        }
        let tt = br.read_bits(2)?;
        let t_idx = tt as usize;
        if seen_transforms[t_idx] {
            return None;
        }
        seen_transforms[t_idx] = true;
        match tt {
            0 | 1 => {
                let sb = br.read_bits(3)?;
                let size_bits = sb as u8 + 2;
                let bx = vp8l_subsample_size(xsize, size_bits);
                let by = vp8l_subsample_size(h16, size_bits);
                vp8l_decode_subimage_bounded(&mut br, bx, by, None)?;
                transform_bytes = transform_bytes.saturating_add(
                    u64::from(bx)
                        .saturating_mul(u64::from(by))
                        .saturating_mul(4),
                );
            }
            2 => {}
            3 => {
                let cts = br.read_bits(8)?;
                let color_table_size = (cts + 1) as u16;
                vp8l_decode_subimage_bounded(&mut br, color_table_size, 1, None)?;
                let bits = if color_table_size <= 2 {
                    3
                } else if color_table_size <= 4 {
                    2
                } else if color_table_size <= 16 {
                    1
                } else {
                    0
                };
                xsize = vp8l_subsample_size(xsize, bits);
            }
            _ => return None,
        }
    }

    // Main ARGB image color cache + meta-Huffman header
    vp8l_read_color_cache_bits(&mut br)?;
    let use_meta = br.read_bits(1)?;
    let mut entropy_px_u64: u64 = 0;
    let mut num_huff_groups: u32 = 1;
    if use_meta == 1 {
        let hb = br.read_bits(3)?;
        let huffman_bits = hb as u8 + 2;
        let hx = vp8l_subsample_size(xsize, huffman_bits);
        let hy = vp8l_subsample_size(h16, huffman_bits);
        let entropy_px = usize::from(hx).checked_mul(usize::from(hy))?;
        if entropy_px == 0 || entropy_px > MAX_VP8L_ENTROPY_PIXELS {
            return None;
        }
        let _entropy_guard = try_reserve_raster_memory((entropy_px as u64).saturating_mul(4))?;
        let mut entropy_pixels = vec![[0u8; 4]; entropy_px];
        vp8l_decode_subimage_bounded(&mut br, hx, hy, Some(&mut entropy_pixels))?;
        for px in &entropy_pixels {
            let meta_code = (u32::from(px[0]) << 8) | u32::from(px[1]);
            if meta_code >= num_huff_groups {
                num_huff_groups = meta_code + 1;
            }
        }
        let max_allowed = (u32::from(hx) * u32::from(hy)).clamp(1, MAX_VP8L_HUFFMAN_GROUPS);
        if num_huff_groups > max_allowed {
            return None;
        }
        entropy_px_u64 = entropy_px as u64;
    }
    let huff_peak = entropy_px_u64
        .saturating_mul(6)
        .saturating_add(32 * 1024)
        .max(
            entropy_px_u64
                .saturating_mul(2)
                .saturating_add(u64::from(num_huff_groups).saturating_mul(32 * 1024)),
        );
    Some(transform_bytes.saturating_add(huff_peak))
}

fn validate_webp_alph_chunk(data: &[u8], expected_w: u32, expected_h: u32) -> Option<u64> {
    let (&header, payload) = data.split_first()?;
    match header & 0x03 {
        0 => {
            let need = u64::from(expected_w).checked_mul(u64::from(expected_h))?;
            ((payload.len() as u64) >= need).then_some(0)
        }
        1 => validate_vp8l_bitstream_bounded(payload, expected_w, expected_h, true),
        _ => None,
    }
}

/// Walks WebP RIFF chunks directly with checked arithmetic, inner frame dimension consistency,
/// lossless meta-Huffman bounding, and strict size bounds so crafted WebP files with forged
/// chunk lengths, mismatched inner VP8/VP8L frame dimensions, or meta-Huffman bombs fail closed
/// before `image-webp` can allocate unbounded buffers (C-1-p001).
fn parse_webp_container(bytes: &[u8], require_complete: bool) -> Option<WebpContainerInfo> {
    if !is_webp_magic(bytes) || bytes.len() < 20 {
        return None;
    }
    let (w, h) = parse_webp_header_dimensions(bytes)?;
    let px = u64::from(w).checked_mul(u64::from(h))?;
    if w == 0 || h == 0 || w > 12_000 || h > 12_000 || px > MAX_RASTER_DECODE_PIXELS {
        return None;
    }
    let riff_size = u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]) as usize;
    if riff_size < 4 {
        return None;
    }
    if require_complete
        && 8usize
            .checked_add(riff_size)
            .is_none_or(|end| end > bytes.len())
    {
        return None;
    }
    let max_chunk_bytes = MAX_RASTER_WORKING_BYTES as usize;
    let is_truncated_probe = !require_complete && bytes.len() >= MAX_HEADER_PROBE_BYTES;
    let mut pos: usize = 12;
    let mut chunks_seen: usize = 0;
    let mut anmf_seen: usize = 0;
    let mut anim_seen: usize = 0;
    let mut top_vp8_seen: usize = 0;
    let mut top_vp8l_seen: usize = 0;
    let mut top_alph_seen: usize = 0;
    let mut is_vp8x = false;
    let mut vp8x_is_animated = false;
    let mut vp8x_has_alpha = false;
    let mut vp8l_has_alpha = false;
    let mut is_lossless = false;
    let mut has_lossless_alpha = false;
    let mut vp8_chunk_bytes: u64 = 0;
    let mut vp8l_extra_bytes: u64 = 0;
    let mut orientation = None;

    while pos < bytes.len() {
        // Allow a single trailing pad byte at container end only when remaining < 8.
        if bytes.len() - pos < 8 {
            if require_complete && bytes.len() - pos > 1 {
                return None;
            }
            break;
        }
        chunks_seen += 1;
        if chunks_seen > MAX_WEBP_RIFF_CHUNKS {
            return None;
        }
        let fourcc = &bytes[pos..pos + 4];
        let chunk_len = u32::from_le_bytes([
            bytes[pos + 4],
            bytes[pos + 5],
            bytes[pos + 6],
            bytes[pos + 7],
        ]) as usize;
        if pos == 12 {
            match fourcc {
                b"VP8X" => {
                    if chunk_len != 10 {
                        return None;
                    }
                    is_vp8x = true;
                }
                b"VP8 " | b"VP8L" => {}
                _ => return None,
            }
        } else if fourcc == b"VP8X" {
            // Duplicate or misplaced VP8X chunk is invalid.
            return None;
        }
        if matches!(fourcc, b"EXIF" | b"ICCP" | b"XMP ")
            && chunk_len > MAX_WEBP_METADATA_CHUNK_BYTES
        {
            return None;
        }
        if chunk_len > max_chunk_bytes {
            return None;
        }
        let data_start = pos.checked_add(8)?;
        let data_end = data_start.checked_add(chunk_len)?;
        let padded_len = chunk_len.checked_add(chunk_len & 1)?;
        let next_pos = data_start.checked_add(padded_len)?;

        if data_end > bytes.len() {
            if require_complete || !is_truncated_probe {
                return None;
            }
            // Even on a truncated header probe, reject mismatched inner VP8/VP8L frame
            // dimensions or illegal ANMF chunks on non-animated containers.
            if (fourcc == b"ANMF" || fourcc == b"ANIM") && (!is_vp8x || !vp8x_is_animated) {
                return None;
            }
            let avail = &bytes[data_start..];
            if fourcc == b"VP8 "
                && avail.len() >= 10
                && !validate_vp8_frame_header(avail, w, h, false)
            {
                return None;
            }
            if fourcc == b"VP8L" && avail.len() >= 5 && !validate_vp8l_frame_header(avail, w, h) {
                return None;
            }
            break;
        }

        let chunk_data = &bytes[data_start..data_end];
        if fourcc == b"VP8X" {
            let flags = chunk_data[0];
            vp8x_is_animated = (flags & 0x02) != 0;
            vp8x_has_alpha = (flags & 0x10) != 0;
        } else if fourcc == b"EXIF" && orientation.is_none() {
            orientation = parse_exif_orientation_slice(chunk_data);
        } else if fourcc == b"ANIM" {
            if !is_vp8x || !vp8x_is_animated || chunk_len != 6 {
                return None;
            }
            anim_seen += 1;
            if anim_seen > 1 {
                return None;
            }
        } else if fourcc == b"VP8 " {
            if vp8x_is_animated {
                return None;
            }
            top_vp8_seen += 1;
            if top_vp8_seen > 1 || top_vp8l_seen > 0 {
                return None;
            }
            if !validate_vp8_frame_header(chunk_data, w, h, require_complete) {
                return None;
            }
            is_lossless = false;
            vp8_chunk_bytes = chunk_len as u64;
        } else if fourcc == b"VP8L" {
            if vp8x_is_animated {
                return None;
            }
            top_vp8l_seen += 1;
            if top_vp8l_seen > 1 || top_vp8_seen > 0 || top_alph_seen > 0 {
                return None;
            }
            if !validate_vp8l_frame_header(chunk_data, w, h) {
                return None;
            }
            if require_complete {
                vp8l_extra_bytes = validate_vp8l_bitstream_bounded(chunk_data, w, h, false)?;
            }
            let bits =
                u32::from_le_bytes([chunk_data[1], chunk_data[2], chunk_data[3], chunk_data[4]]);
            vp8l_has_alpha = ((bits >> 28) & 1) != 0;
            is_lossless = true;
        } else if fourcc == b"ALPH" {
            if !is_vp8x || vp8x_is_animated {
                return None;
            }
            top_alph_seen += 1;
            if top_alph_seen > 1 || top_vp8l_seen > 0 {
                return None;
            }
            if require_complete {
                vp8l_extra_bytes = validate_webp_alph_chunk(chunk_data, w, h)?;
            }
            if chunk_data.first().is_some_and(|&hdr| (hdr & 0x03) == 1) {
                has_lossless_alpha = true;
            }
        } else if fourcc == b"ANMF" {
            // Security (C-1-p001): Strictly forbid `ANMF` chunks unless `VP8X` declared the
            // animation flag (`0x02`). `image-webp::read_data()` otherwise promotes an `ANMF`
            // sub-chunk `ALPH` (e.g. 1x1) into top-level `self.chunks[ALPH]` and decodes it at
            // full canvas dimensions (e.g. 16x16), desyncing into trailing meta-Huffman bombs!
            if !is_vp8x || !vp8x_is_animated {
                return None;
            }
            if chunk_len < 24 {
                return None;
            }
            anmf_seen += 1;
            let fx = (u32::from(chunk_data[0])
                | (u32::from(chunk_data[1]) << 8)
                | (u32::from(chunk_data[2]) << 16))
                .checked_mul(2)?;
            let fy = (u32::from(chunk_data[3])
                | (u32::from(chunk_data[4]) << 8)
                | (u32::from(chunk_data[5]) << 16))
                .checked_mul(2)?;
            let fw = 1u32
                + (u32::from(chunk_data[6])
                    | (u32::from(chunk_data[7]) << 8)
                    | (u32::from(chunk_data[8]) << 16));
            let fh = 1u32
                + (u32::from(chunk_data[9])
                    | (u32::from(chunk_data[10]) << 8)
                    | (u32::from(chunk_data[11]) << 16));
            if fw == 0 || fh == 0 || fx.checked_add(fw)? > w || fy.checked_add(fh)? > h {
                return None;
            }
            // Enforce strict RFC 9649 ANMF sub-chunk grammar (`[VP8 ]`, `[VP8L]`, or `[ALPH, VP8 ]`)
            // so `image-webp` (which skips checking the FourCC after `ALPH` and feeds any chunk
            // directly into `Vp8Decoder::decode_frame`) can NEVER decode an unvalidated sub-chunk
            // like `JUNK` (C-1-p001). Run full bitstream pre-parsing ONLY on frame 0 (`anmf_seen == 1`),
            // which is the sole frame `WebPDecoder::read_image()` decodes, eliminating multi-frame
            // animation heap churn while still enforcing strict header/grammar bounds on all frames.
            let validate_full_bitstream = require_complete && anmf_seen == 1;
            let mut sub_pos = data_start.checked_add(16)?;
            let mut saw_alph = false;
            let mut saw_frame_data = false;
            while sub_pos < data_end {
                if data_end - sub_pos < 8 {
                    // Reject unaligned trailing junk inside ANMF payload
                    if data_end - sub_pos > 1 {
                        return None;
                    }
                    break;
                }
                if saw_frame_data {
                    // No additional sub-chunks are permitted after the frame bitstream
                    return None;
                }
                let sub_fourcc = &bytes[sub_pos..sub_pos + 4];
                let sub_len = u32::from_le_bytes([
                    bytes[sub_pos + 4],
                    bytes[sub_pos + 5],
                    bytes[sub_pos + 6],
                    bytes[sub_pos + 7],
                ]) as usize;
                let sub_start = sub_pos.checked_add(8)?;
                let sub_end = sub_start.checked_add(sub_len)?;
                if sub_end > data_end {
                    return None;
                }
                let sub_data = &bytes[sub_start..sub_end];
                match sub_fourcc {
                    b"ALPH" if !saw_alph => {
                        saw_alph = true;
                        if validate_full_bitstream {
                            vp8l_extra_bytes = validate_webp_alph_chunk(sub_data, fw, fh)?;
                        }
                        if anmf_seen == 1 && sub_data.first().is_some_and(|&hdr| (hdr & 0x03) == 1)
                        {
                            has_lossless_alpha = true;
                        }
                    }
                    b"VP8 " => {
                        saw_frame_data = true;
                        if !validate_vp8_frame_header(sub_data, fw, fh, validate_full_bitstream) {
                            return None;
                        }
                        if anmf_seen == 1 {
                            is_lossless = false;
                            vp8_chunk_bytes = sub_len as u64;
                        }
                    }
                    b"VP8L" if !saw_alph => {
                        saw_frame_data = true;
                        if !validate_vp8l_frame_header(sub_data, fw, fh) {
                            return None;
                        }
                        if validate_full_bitstream {
                            vp8l_extra_bytes =
                                validate_vp8l_bitstream_bounded(sub_data, fw, fh, false)?;
                        }
                        if anmf_seen == 1 {
                            is_lossless = true;
                        }
                    }
                    // Any unknown/unexpected FourCC (e.g. `JUNK` after `ALPH`, duplicate `ALPH`,
                    // or `ALPH` + `VP8L`) is hard-rejected.
                    _ => return None,
                }
                let sub_padded = sub_len.checked_add(sub_len & 1)?;
                sub_pos = sub_start.checked_add(sub_padded)?;
            }
            if !saw_frame_data {
                return None;
            }
        }

        pos = next_pos;
    }

    if require_complete && is_vp8x {
        if vp8x_is_animated {
            if anim_seen == 0 || anmf_seen == 0 {
                return None;
            }
        } else {
            if (top_vp8_seen == 0) == (top_vp8l_seen == 0) {
                return None;
            }
            if vp8x_has_alpha && top_vp8_seen == 1 && top_alph_seen == 0 {
                return None;
            }
        }
    }

    let has_alpha = if is_vp8x {
        vp8x_has_alpha
    } else if top_vp8l_seen > 0 {
        vp8l_has_alpha
    } else {
        false
    };

    Some(WebpContainerInfo {
        width: w,
        height: h,
        orientation,
        is_animated: is_vp8x && vp8x_is_animated,
        has_alpha,
        is_lossless,
        has_lossless_alpha,
        vp8_chunk_bytes,
        vp8l_extra_bytes,
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct JpegHeaderInfo {
    width: u32,
    height: u32,
    is_progressive: bool,
    num_components: usize,
    sampling: [(u8, u8); 4],
    first_sos_components: usize,
}

/// Lightweight bounded JPEG marker pre-scanner extracting SOF frame dimensions/sampling
/// and the first SOS component count while enforcing strict header framing and a 2 MiB
/// cumulative metadata cap (`APP1`/`APP2`/`APP13`) BEFORE `JpegDecoder::new` runs.
///
/// Fails closed on every construct where `zune-jpeg 0.5.15` (under `set_strict_mode(false)`)
/// diverges from standard JPEG header framing:
/// - `0x00 | 0x01 | 0xD0..=0xD8` (treated as length-prefixed unknown markers by `zune-jpeg`)
/// - `APP0` (`0xE0`) with `seg_len == 6` (`zune-jpeg` over-reads 1 byte past `APP0`)
/// - duplicate `SOF` markers, non-8-bit precision, or inexact `SOF`/`SOS`/`DRI` lengths
/// - unsupported `DAC`/`DNL`/non-DCT `SOF` markers or premature `EOI`
fn parse_jpeg_header_info(bytes: &[u8]) -> Option<JpegHeaderInfo> {
    if bytes.len() < 4 || bytes[0] != 0xFF || bytes[1] != 0xD8 {
        return None;
    }
    struct JpegSofInfo {
        width: u32,
        height: u32,
        is_progressive: bool,
        num_components: usize,
        sampling: [(u8, u8); 4],
    }

    const MAX_MARKERS: usize = 4096;
    let mut pos = 2usize;
    let mut markers_seen = 0usize;
    let mut metadata_bytes = 0usize;
    let mut sof: Option<JpegSofInfo> = None;
    let mut first_sos_components: Option<usize> = None;

    while pos < bytes.len() && markers_seen < MAX_MARKERS {
        if bytes[pos] != 0xFF {
            return None;
        }
        while pos < bytes.len() && bytes[pos] == 0xFF {
            pos += 1;
        }
        if pos >= bytes.len() {
            return None;
        }
        let marker = bytes[pos];
        pos += 1;
        markers_seen += 1;

        // Fail closed on stuffed `0x00`, `TEM` (`0x01`), `RST0..=RST7`/`SOI` (`0xD0..=0xD8`),
        // premature `EOI` (`0xD9`), and unsupported `DAC` (`0xCC`) / `DNL` (`0xDC`).
        // `zune-jpeg 0.5.15` interprets `0x01` and `0xD0..=0xD8` via its wildcard length-skip
        // arm instead of zero-length standalone markers, creating a parser differential.
        if matches!(marker, 0x00 | 0x01 | 0xCC | 0xD0..=0xD9 | 0xDC) {
            return None;
        }

        if pos + 2 > bytes.len() {
            return None;
        }
        let seg_len = usize::from(u16::from_be_bytes([bytes[pos], bytes[pos + 1]]));
        if seg_len < 2 || pos + seg_len > bytes.len() {
            return None;
        }
        // `zune-jpeg 0.5.15` over-reads 1 byte on `APP0` with `length == 6` (`length > 5` reads
        // 5 bytes instead of 4), causing stream desynchronization under non-strict mode.
        if marker == 0xE0 && seg_len == 6 {
            return None;
        }
        let payload = &bytes[pos + 2..pos + seg_len];
        pos += seg_len;

        // Bound cumulative `APP1` (EXIF/XMP/Extended XMP), `APP2` (ICC/HDR/MPF), and `APP13`
        // (IPTC) metadata to 2 MiB before `JpegDecoder::new` parses headers so Extended XMP
        // reassembly cannot allocate up to ~191 MiB outside `RASTER_MEMORY_USED`.
        if matches!(marker, 0xE1 | 0xE2 | 0xED) {
            metadata_bytes = metadata_bytes.saturating_add(payload.len());
            if metadata_bytes > MAX_RASTER_METADATA_BYTES {
                return None;
            }
        }

        match marker {
            // SOF0 (baseline), SOF1 (extended sequential), SOF2 (progressive).
            0xC0..=0xC2 => {
                if sof.is_some() || payload.len() < 6 || payload[0] != 8 {
                    return None;
                }
                let height = u32::from(u16::from_be_bytes([payload[1], payload[2]]));
                let width = u32::from(u16::from_be_bytes([payload[3], payload[4]]));
                let num_components = usize::from(payload[5]);
                let px = u64::from(width).checked_mul(u64::from(height))?;
                if width == 0
                    || height == 0
                    || width > 12_000
                    || height > 12_000
                    || px > MAX_RASTER_DECODE_PIXELS
                    || !(1..=4).contains(&num_components)
                    || seg_len != 8 + num_components * 3
                {
                    return None;
                }
                let mut sampling = [(1u8, 1u8); 4];
                for (i, slot) in sampling.iter_mut().take(num_components).enumerate() {
                    let hv = payload[6 + i * 3 + 1];
                    let h_samp = hv >> 4;
                    let v_samp = hv & 0x0F;
                    if !(1..=4).contains(&h_samp) || !(1..=4).contains(&v_samp) {
                        return None;
                    }
                    *slot = (h_samp, v_samp);
                }
                sof = Some(JpegSofInfo {
                    width,
                    height,
                    is_progressive: marker == 0xC2,
                    num_components,
                    sampling,
                });
            }
            // Unsupported SOF variants (lossless / differential / arithmetic): fail closed.
            0xC3 | 0xC5..=0xC7 | 0xC9..=0xCB | 0xCD..=0xCF => return None,
            // DRI must have exact length 4 (matching `zune-jpeg`).
            0xDD => {
                if seg_len != 4 {
                    return None;
                }
            }
            // First SOS marker: extract scan component count (`Ns`) and stop before entropy data.
            0xDA => {
                if sof.is_none() || payload.is_empty() {
                    return None;
                }
                let ns = usize::from(payload[0]);
                if !(1..=4).contains(&ns) || seg_len != 6 + ns * 2 {
                    return None;
                }
                first_sos_components = Some(ns);
                break;
            }
            _ => {}
        }
    }

    let sof = sof?;
    let first_sos_components = first_sos_components?;

    // Continue a bounded scan through post-SOS entropy-coded data and inter-scan markers
    // until `EOI` (`0xD9`). `zune-jpeg 0.5.15` invokes `parse_marker_inner` on post-SOS
    // `APP1`/`APP2`/`APP13` markers in both progressive (`SOF2`) and baseline (`SOF0`) scans,
    // accumulating Extended XMP, ICC, and Gain Map vectors without a cap; bounding cumulative
    // pre+post-SOS metadata to `MAX_RASTER_METADATA_BYTES` (2 MiB) closes that bypass while
    // stopping cleanly at `EOI` (preserving UltraHDR/MPF trailing payloads).
    const MAX_POST_SOS_MARKERS: usize = 4096;
    const MAX_SCANS: usize = 64;
    let mut post_markers_seen = 0usize;
    let mut scans_seen = 1usize;
    let mut in_scan = true;

    while pos < bytes.len() {
        let marker = if in_scan {
            let Some(rel) = bytes[pos..].iter().position(|&b| b == 0xFF) else {
                break;
            };
            pos += rel + 1;
            while pos < bytes.len() && bytes[pos] == 0xFF {
                pos += 1;
            }
            if pos >= bytes.len() {
                break;
            }
            let m = bytes[pos];
            pos += 1;
            match m {
                // Byte-stuffed literal 0xFF or standalone RST0..=RST7 inside entropy scan.
                0x00 | 0xD0..=0xD7 => continue,
                // End of image: stop scanning.
                0xD9 => break,
                _ => {
                    in_scan = false;
                    m
                }
            }
        } else {
            if bytes[pos] != 0xFF {
                return None;
            }
            while pos < bytes.len() && bytes[pos] == 0xFF {
                pos += 1;
            }
            if pos >= bytes.len() {
                return None;
            }
            let m = bytes[pos];
            pos += 1;
            m
        };

        if marker == 0xD9 {
            break;
        }
        post_markers_seen += 1;
        if post_markers_seen > MAX_POST_SOS_MARKERS {
            return None;
        }
        // Reject framing differentials, duplicate/unsupported SOF, DAC/DNL, and standalone
        // markers outside entropy scan data.
        if matches!(
            marker,
            0x00 | 0x01 | 0xC0..=0xC3 | 0xC5..=0xCF | 0xD0..=0xD8 | 0xDC
        ) {
            return None;
        }
        if pos + 2 > bytes.len() {
            return None;
        }
        let seg_len = usize::from(u16::from_be_bytes([bytes[pos], bytes[pos + 1]]));
        if seg_len < 2 || pos + seg_len > bytes.len() {
            return None;
        }
        if marker == 0xE0 && seg_len == 6 {
            return None;
        }
        if marker == 0xDD && seg_len != 4 {
            return None;
        }
        let payload = &bytes[pos + 2..pos + seg_len];
        pos += seg_len;

        if matches!(marker, 0xE1 | 0xE2 | 0xED) {
            metadata_bytes = metadata_bytes.saturating_add(payload.len());
            if metadata_bytes > MAX_RASTER_METADATA_BYTES {
                return None;
            }
        }
        if marker == 0xDA {
            scans_seen += 1;
            if scans_seen > MAX_SCANS || payload.is_empty() {
                return None;
            }
            let ns = usize::from(payload[0]);
            if !(1..=4).contains(&ns) || seg_len != 6 + ns * 2 {
                return None;
            }
            in_scan = true;
        }
    }

    Some(JpegHeaderInfo {
        width: sof.width,
        height: sof.height,
        is_progressive: sof.is_progressive,
        num_components: sof.num_components,
        sampling: sof.sampling,
        first_sos_components,
    })
}

/// Lightweight bounded GIF header pre-scanner walking the Logical Screen Descriptor,
/// optional Global Color Table, and Extension blocks up to the first Image Descriptor
/// (`0x2C`), rejecting oversized dimensions or cumulative Application Extension (`0x21 0xFF`)
/// payloads exceeding `MAX_RASTER_METADATA_BYTES` (2 MiB) before `GifDecoder::new` can
/// allocate up to ~95 MiB of unbudgeted XMP + ICC metadata buffers inside `gif 0.14.2`.
fn parse_gif_header_info(bytes: &[u8]) -> Option<(u32, u32)> {
    if bytes.len() < 13 || !(bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a")) {
        return None;
    }
    let width = u32::from(u16::from_le_bytes([bytes[6], bytes[7]]));
    let height = u32::from(u16::from_le_bytes([bytes[8], bytes[9]]));
    let px = u64::from(width).checked_mul(u64::from(height))?;
    if width == 0
        || height == 0
        || width > 12_000
        || height > 12_000
        || px > MAX_RASTER_DECODE_PIXELS
    {
        return None;
    }
    let packed = bytes[10];
    let gct_size = if (packed & 0x80) != 0 {
        3usize * (1usize << (usize::from(packed & 0x07) + 1))
    } else {
        0
    };
    let mut pos = 13usize.checked_add(gct_size)?;
    if pos > bytes.len() {
        return None;
    }

    const MAX_HEADER_BLOCKS: usize = 4096;
    const MAX_TOTAL_SUBBLOCKS: usize = 65_536;
    let mut blocks_seen = 0usize;
    let mut subblocks_seen = 0usize;
    let mut app_ext_bytes = 0usize;

    while pos < bytes.len() && blocks_seen < MAX_HEADER_BLOCKS {
        let intro = bytes[pos];
        pos += 1;
        blocks_seen += 1;
        match intro {
            // First Image Descriptor reached: validate minimum 9-byte descriptor is present.
            0x2C => {
                if pos.checked_add(9).is_none_or(|end| end > bytes.len()) {
                    return None;
                }
                return Some((width, height));
            }
            // Extension block (`0x21 <label> <sub-blocks...> 0x00`).
            0x21 => {
                if pos >= bytes.len() {
                    return None;
                }
                let label = bytes[pos];
                pos += 1;
                loop {
                    if pos >= bytes.len() || subblocks_seen >= MAX_TOTAL_SUBBLOCKS {
                        return None;
                    }
                    let sub_len = usize::from(bytes[pos]);
                    pos += 1;
                    subblocks_seen += 1;
                    if sub_len == 0 {
                        break;
                    }
                    if pos.checked_add(sub_len).is_none_or(|end| end > bytes.len()) {
                        return None;
                    }
                    if label == 0xFF {
                        app_ext_bytes = app_ext_bytes.saturating_add(sub_len);
                        if app_ext_bytes > MAX_RASTER_METADATA_BYTES {
                            return None;
                        }
                    }
                    pos += sub_len;
                }
            }
            // Trailer before any image or unexpected introducer: fail closed.
            _ => return None,
        }
    }
    None
}

/// Computes `zune-jpeg`'s simultaneous full-frame `Vec<i16>` MCU buffer allocation for
/// progressive (`SOF2`) and multi-scan baseline (`first_sos_components < num_components`)
/// JPEGs (`zune-jpeg 0.5.15`: `mcu_prog.rs:99-105`, `mcu.rs:173-184`). Single-scan
/// baseline interleaved JPEGs stream one MCU row at a time and return `0`.
fn jpeg_decoder_extra_bytes(info: &JpegHeaderInfo) -> u64 {
    if !info.is_progressive && info.first_sos_components >= info.num_components {
        return 0;
    }
    if info.num_components == 1 {
        let mcu_x = u64::from(info.width).div_ceil(8);
        let mcu_y = u64::from(info.height).div_ceil(8);
        return mcu_x
            .saturating_mul(mcu_y)
            .saturating_mul(64)
            .saturating_mul(2);
    }
    let active = &info.sampling[..info.num_components];
    let h_max = active
        .iter()
        .map(|&(h, _)| u64::from(h))
        .max()
        .unwrap_or(1)
        .max(1);
    let v_max = active
        .iter()
        .map(|&(_, v)| u64::from(v))
        .max()
        .unwrap_or(1)
        .max(1);
    let mcu_x = u64::from(info.width).div_ceil(h_max.saturating_mul(8));
    let mcu_y = u64::from(info.height).div_ceil(v_max.saturating_mul(8));
    let mcu_blocks = mcu_x.saturating_mul(mcu_y).saturating_mul(64);
    active.iter().fold(0u64, |acc, &(h, v)| {
        acc.saturating_add(
            mcu_blocks
                .saturating_mul(u64::from(h))
                .saturating_mul(u64::from(v))
                .saturating_mul(2),
        )
    })
}

fn probe_dims_reader<R: std::io::BufRead + std::io::Seek>(reader: R) -> Option<ImageMetadata> {
    use image::{ImageDecoder, ImageReader, metadata::Orientation as Or};
    let mut rdr = ImageReader::new(reader).with_guessed_format().ok()?;
    // Keep pre-decode header allocation strictly bounded (2 MiB) so crafted PNG `iCCP`
    // chunks cannot decompress up to 16-64 MiB outside `RASTER_MEMORY_USED`.
    rdr.limits(img_limits(2));
    let mut dec = rdr.into_decoder().ok()?;
    let (rw, rh) = dec.dimensions();
    let (w, h) = if matches!(
        dec.orientation().ok(),
        Some(Or::Rotate90 | Or::Rotate270 | Or::Rotate90FlipH | Or::Rotate270FlipH)
    ) {
        (rh, rw)
    } else {
        (rw, rh)
    };
    sanitize_client_image_dimensions(i32::try_from(w).ok(), i32::try_from(h).ok())
}

fn probe_dims_slice(bytes: &[u8]) -> Option<ImageMetadata> {
    use image::metadata::Orientation as Or;
    let slice = &bytes[..bytes.len().min(MAX_HEADER_PROBE_BYTES)];
    if is_webp_magic(slice) {
        let info = parse_webp_container(slice, false)?;
        let (w, h) = if matches!(
            info.orientation,
            Some(Or::Rotate90 | Or::Rotate270 | Or::Rotate90FlipH | Or::Rotate270FlipH)
        ) {
            (info.height, info.width)
        } else {
            (info.width, info.height)
        };
        return sanitize_client_image_dimensions(i32::try_from(w).ok(), i32::try_from(h).ok());
    }
    probe_dims_reader(std::io::Cursor::new(slice))
}

fn probe_dims_from_path_bounded(path: &Path) -> Option<ImageMetadata> {
    use std::io::Read as _;
    let file = std::fs::File::open(path).ok()?;
    let mut buf = Vec::new();
    file.take(MAX_HEADER_PROBE_BYTES as u64)
        .read_to_end(&mut buf)
        .ok()?;
    probe_dims_slice(&buf)
}

fns! {
    fn bad_err(c: &'static str, m: impl Into<String>) -> ApiError => ApiError::bad_request(c, m);
    fn lease_lost_err() -> ApiError => bad_err("upload_lease_lost", "上传租约已失效，请重新上传");
    pub fn direct_upload_window_secs(sz: i64, ttl: i64) -> i64 => ttl.max(60).saturating_add(sz.max(0) / DIRECT_UPLOAD_MIN_BYTES_PER_SEC).min(MAX_DIRECT_UPLOAD_WINDOW_SECS);
    pub fn validate_file_metadata(n: &str, m: &str, sz: i64) -> ApiResult<()> => validate_file_with_policy(n, m, sz, MAX_FILE_SIZE, &[]);
    pub fn checksum_hex(b: &[u8]) -> String => format!("{:x}", Sha256::digest(b));
    pub fn validate_avatar_metadata(m: &str, sz: i64, up: bool) -> ApiResult<()> => validate_avatar_metadata_with_max(m, sz, up, MAX_AVATAR_SIZE);
    fn img_meta(width: i32, height: i32, thumbhash: Option<String>) -> ImageMetadata => ImageMetadata { width, height, thumbhash };
    pub fn thumbnail_object_key(k: &str) -> String => format!("{k}-thumb");
    pub fn is_raster_thumbnail_mime(m: &str) -> bool => matches!(m.trim().to_ascii_lowercase().as_str(), "image/png" | "image/jpeg" | "image/jpg" | "image/gif" | "image/webp" | "image/bmp");
    pub fn is_video_thumbnail_mime(m: &str) -> bool => m.split(';').next().unwrap_or("").trim().to_ascii_lowercase().starts_with("video/");
    fn media_thumbnail_family(m: &str) -> Option<&'static str> => if is_raster_thumbnail_mime(m) { Some("raster") } else if is_video_thumbnail_mime(m) { Some("video") } else { None };
    pub(crate) fn storage_object_ref_lock_key(k: &str, l: &FileStorageLocation) -> String => format!("{}|{}|{}|{}", k, l.backend.as_deref().unwrap_or(""), l.endpoint.as_deref().unwrap_or(""), l.bucket.as_deref().unwrap_or(""));
    pub fn probe_raster_image_dimensions(b: &[u8]) -> Option<ImageMetadata> => probe_dims_slice(b);
    pub fn probe_raster_image_dimensions_from_path(p: &Path) -> Option<ImageMetadata> => probe_dims_from_path_bounded(p);
    pub fn analyze_raster_image_metadata_fast(b: &[u8]) -> Option<ImageMetadata> => { let (dec, _guard) = decode_oriented_raster_guarded(b)?; meta_from_decoded(&dec) };
    pub fn generate_raster_thumbnail(b: &[u8]) -> Option<(Vec<u8>, &'static str)> => generate_bounded_webp_thumbnail(b, DEFAULT_THUMBNAIL_MAX_DIM);
    pub fn generate_bounded_webp_thumbnail(b: &[u8], d: u32) -> Option<(Vec<u8>, &'static str)> => { let (dec, _guard) = decode_oriented_raster_guarded(b)?; Some((resize_and_encode_webp(dec, d)?, "image/webp")) };
    pub fn presign_expiry() -> UtcDt => Utc::now() + Duration::minutes(PRESIGN_TTL_MINUTES);
    fn is_valid_mime(mime: &str) -> bool => { let (m, tok) = (mime.trim(), |p: &str| !p.is_empty() && p.bytes().all(|b| b.is_ascii_alphanumeric() || b"!#$&^_.+-".contains(&b))); m.split_once('/').is_some_and(|(k, s)| m.len() <= 128 && !s.contains('/') && tok(k) && tok(s)) };
    pub fn normalize_checksum(checksum: Option<&str>) -> ApiResult<String> => { let c = checksum.unwrap_or("").trim().to_ascii_lowercase(); if !c.is_empty() && (c.len() != 64 || !c.chars().all(|v| v.is_ascii_hexdigit())) { Err(bad_err("checksum_invalid", "checksum 格式不合法")) } else { Ok(c) } };
    pub fn normalize_file_purpose(raw: Option<&str>) -> ApiResult<&'static str> => match raw.map(str::trim).filter(|v| !v.is_empty()) { None | Some(FILE_PURPOSE_ATTACHMENT) => Ok(FILE_PURPOSE_ATTACHMENT), Some(FILE_PURPOSE_AVATAR) => Ok(FILE_PURPOSE_AVATAR), Some(_) => Err(bad_err("invalid_file_purpose", "不支持的文件用途类型")) };
    pub fn sanitize_client_image_dimensions(width: Option<i32>, height: Option<i32>) -> Option<ImageMetadata> => width.zip(height).filter(|&(w, h)| (1..=12_000).contains(&w) && (1..=12_000).contains(&h) && (w as u64) * (h as u64) <= 64_000_000).map(|(w, h)| img_meta(w, h, None));
    fn loc_from_row(r: &PgRow) -> FileStorageLocation => FileStorageLocation { backend: r.try_get("storage_backend").ok().flatten(), endpoint: r.try_get("storage_endpoint").ok().flatten(), bucket: r.try_get("storage_bucket").ok().flatten() };
    pub(crate) fn file_from_row(row: &PgRow) -> StoredFile => from_row!(row => StoredFile { id, workspace_id, uploader_id, object_key, name, mime, size, checksum, uploaded_at, presign_expires_at, upload_started_at, upload_lease; superseded_object_key = None, storage_location = loc_from_row(row) });
    fn parse_upload_spool_ids(name: &str) -> Option<(Uuid, Uuid)> => name.strip_prefix("upload-spool-")?.strip_suffix(".tmp").filter(|s| s.len() == 73 && s.as_bytes()[36] == b'-').and_then(|s| Some((Uuid::parse_str(&s[..36]).ok()?, Uuid::parse_str(&s[37..]).ok()?)));
    fn parse_nb_blob_spool_ids(name: &str) -> Option<(Uuid, Uuid)> => name.strip_prefix("nb-blob-spool-")?.strip_suffix(".tmp").filter(|s| s.len() == 73 && s.as_bytes()[36] == b'-').and_then(|s| Some((Uuid::parse_str(&s[..36]).ok()?, Uuid::parse_str(&s[37..]).ok()?)));
    fn img_limits(alloc_mb: u64) -> image::Limits => { let mut l = image::Limits::default(); l.max_image_width = Some(12_000); l.max_image_height = Some(12_000); l.max_alloc = Some(alloc_mb * 1024 * 1024); l };
    fn escape_like(s: &str) -> String => s.chars().fold(String::with_capacity(s.len()), |mut o, c| { if matches!(c, '\\' | '%' | '_') { o.push('\\'); } o.push(c); o });
    pub fn analyze_raster_image_and_thumbnail(bytes: &[u8], max_dim: u32) -> Option<RasterImageAnalysis> => { let (dec, _guard) = decode_oriented_raster_guarded(bytes)?; let m = meta_from_decoded(&dec)?; Some(RasterImageAnalysis { width: m.width, height: m.height, thumbhash: m.thumbhash, thumbnail_bytes: resize_and_encode_webp(dec, max_dim)?, thumbnail_mime: "image/webp" }) };
    pub fn validate_avatar_metadata_with_max(m: &str, sz: i64, up: bool, max_b: i64) -> ApiResult<()> => {
        let eff = max_b.max(1024);
        err_if! {
            !up => bad_err("avatar_not_uploaded", "头像文件尚未上传完成");
            !matches!(m, "image/png" | "image/jpeg" | "image/webp") => bad_err("avatar_type_unsupported", "头像仅支持 PNG、JPEG 或 WebP");
            sz > eff => bad_err("avatar_too_large", format!("头像不能超过 {}MB", (eff / (1024 * 1024)).max(1)));
        }
        Ok(())
    };
    pub fn validate_file_with_policy(n: &str, m: &str, sz: i64, max_b: i64, blk: &[String]) -> ApiResult<()> => {
        let n = n.trim();
        err_if! { n.is_empty() || matches!(n, "." | "..") || n.chars().count() > 255 || n.contains(['/', '\\']) || n.chars().any(is_unsafe_filename_char) => bad_err("file_name_length", "文件名不合法，需在 1–255 个字符之间且不含路径分隔符或控制字符"); }
        let stripped: String = n.chars().filter(|&c| !is_unsafe_filename_char(c)).collect();
        let low = stripped.to_ascii_lowercase();
        let trimmed_low = low.trim_end_matches(|c: char| c == '.' || c.is_whitespace());
        for t in blk.iter().map(|s| s.trim().to_ascii_lowercase()).filter(|s| !s.is_empty()) {
            let dot = if t.starts_with('.') { t } else { format!(".{t}") };
            err_if! { low.ends_with(&dot) || trimmed_low.ends_with(&dot) => bad_err("file_extension_blocked", format!("安全策略禁止上传 {dot} 类型文件")); }
        }
        err_if! { sz <= 0 => bad_err("file_empty", "文件不能为空"); sz > max_b => ApiError::PayloadTooLarge; }
        normalize_mime(m, n).map(|_| ())
    };
    pub fn normalize_mime(raw: &str, fname: &str) -> ApiResult<String> => {
        err_if! { raw.chars().any(char::is_control) => bad_err("file_type_unsupported", "不支持的文件类型"); }
        let base = raw.split(';').next().unwrap_or("").trim().to_ascii_lowercase();
        let norm = match base.as_str() {
            "" | "application/octet-stream" | "binary/octet-stream" => infer_mime_from_filename(fname).to_string(),
            _ if is_valid_mime(&base) => base,
            _ => return Err(bad_err("file_type_unsupported", "不支持的文件类型")),
        };
        if crate::storage::is_active_web_content(&norm, Some(fname)) {
            Ok("application/octet-stream".to_string())
        } else {
            Ok(norm)
        }
    };
    pub fn infer_mime_from_filename(file_name: &str) -> &'static str => {
        let t = file_name.trim();
        if matches!(t.to_ascii_lowercase().as_str(), "dockerfile" | "makefile") { return "text/plain"; }
        let Some((_, ext)) = t.rsplit_once('.').filter(|(s, _)| !s.is_empty()) else { return "application/octet-stream"; };
        let ext = ext.to_ascii_lowercase();
        MIME_SPECS.split('|').find_map(|e| e.split_once(':').filter(|(_, xs)| xs.split(',').any(|x| x == ext)).map(|(m, _)| m)).unwrap_or("application/octet-stream")
    };
    pub fn spawn_deleted_storage_object_flush(state: AppState) => {
        use std::sync::atomic::{AtomicBool, Ordering};
        static BUSY: AtomicBool = AtomicBool::new(false);
        struct BusyGuard(&'static AtomicBool);
        impl Drop for BusyGuard {
            fn drop(&mut self) {
                self.0.store(false, Ordering::Release);
            }
        }
        if !BUSY.swap(true, Ordering::AcqRel) {
            let guard = BusyGuard(&BUSY);
            tokio::spawn(async move {
                let _guard = guard;
                let _ = flush_deleted_storage_objects(&state, 64).await;
            });
        }
    };
    pub fn spawn_storage_lease_sweeper(state: AppState, interval: StdDuration) -> tokio::task::JoinHandle<()> => {
        let (mut shutdown, period, d15m) = (state.shutdown.clone(), interval.max(StdDuration::from_millis(25)), StdDuration::from_secs(900));
        tokio::spawn(async move {
            let mut ticker = tokio::time::interval(period);
            ticker.tick().await;
            loop {
                tokio::select! {
                    () = crate::state::wait_for_shutdown(&mut shutdown) => break,
                    _ = ticker.tick() => {
                        let _ = cleanup_stale_uploads_for_state(&state).await;
                        let _ = cleanup_stale_spool_files_for_state(&state, d15m).await;
                        let _ = crate::ops_web::reconcile_stranded_gc_jobs(&state.db).await;
                        let _ = cleanup_orphan_avatar_files(&state.db, d15m).await;
                        let _ = flush_deleted_storage_objects(&state, 64).await;
                    }
                }
            }
        })
    };
    fn decode_oriented_raster_guarded(bytes: &[u8]) -> Option<(image::DynamicImage, RasterMemoryGuard)> => {
        use image::{ImageDecoder, ImageFormat, ImageReader, metadata::Orientation};
        let mut rdr = ImageReader::new(std::io::Cursor::new(bytes)).with_guessed_format().ok()?;
        let format = rdr.format();

        // Pre-validate container/header framing, metadata limits, and pre-decode input copies
        // BEFORE `rdr.into_decoder()` runs, because `image 0.25.10` only propagates `rdr.limits`
        // to `PngDecoder` during construction (ignoring it for `JpegDecoder` and `GifDecoder`).
        let webp_info = if is_webp_magic(bytes) || format == Some(ImageFormat::WebP) {
            let info = parse_webp_container(bytes, true)?;
            let px = u64::from(info.width).checked_mul(u64::from(info.height))?;
            let est_decoded = px.saturating_mul(if info.has_alpha { 4 } else { 3 });
            let est_extra = webp_decoder_extra_bytes(&info, px);
            if est_decoded == 0
                || est_decoded > MAX_RASTER_DECODED_BYTES
                || est_decoded.saturating_add(est_extra) > MAX_RASTER_WORKING_BYTES
            {
                return None;
            }
            Some(info)
        } else {
            None
        };
        let mut pre_guard: Option<RasterMemoryGuard> = None;
        let jpeg_info = if format == Some(ImageFormat::Jpeg) || bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
            let info = parse_jpeg_header_info(bytes)?;
            let px = u64::from(info.width).checked_mul(u64::from(info.height))?;
            let est_decoded = px.saturating_mul(if info.num_components == 1 { 1 } else { 3 });
            // `image::codecs::jpeg::JpegDecoder::new` copies the entire input slice into
            // `JpegDecoder.input: Vec<u8>` (kept live through `read_image`); include it in
            // `decoder_extra_bytes` AND reserve it in `RASTER_MEMORY_USED` BEFORE `into_decoder()`.
            let input_copy_bytes = bytes.len() as u64;
            let est_extra = jpeg_decoder_extra_bytes(&info).saturating_add(input_copy_bytes);
            if est_decoded == 0
                || est_decoded > MAX_RASTER_DECODED_BYTES
                || est_decoded.saturating_add(est_extra) > MAX_RASTER_WORKING_BYTES
            {
                return None;
            }
            if input_copy_bytes > 0 {
                pre_guard = Some(try_reserve_raster_memory(input_copy_bytes)?);
            }
            Some(info)
        } else {
            None
        };
        let gif_dims = if format == Some(ImageFormat::Gif)
            || bytes.starts_with(b"GIF87a")
            || bytes.starts_with(b"GIF89a")
        {
            Some(parse_gif_header_info(bytes)?)
        } else {
            None
        };

        // Keep pre-decode header/metadata allocation strictly capped (2 MiB) before
        // `try_reserve_raster_memory` so PNG `iCCP` decompression inside `into_decoder()`
        // cannot allocate up to 64 MiB unbudgeted memory (`png::Limits::bytes` only bounds
        // internal metadata/scanline buffers; oversized ICC profiles are safely skipped).
        rdr.limits(img_limits(2));
        let mut dec = rdr.into_decoder().ok()?;
        let (w, h) = dec.dimensions();
        if let Some(ref info) = jpeg_info
            && (info.width != w || info.height != h)
        {
            return None;
        }
        if let Some((gw, gh)) = gif_dims
            && (gw != w || gh != h)
        {
            return None;
        }
        let px = u64::from(w).checked_mul(u64::from(h))?;
        if w == 0 || h == 0 || w > 12_000 || h > 12_000 || px > MAX_RASTER_DECODE_PIXELS { return None; }
        let decoded_bytes = dec.total_bytes();
        // Never invoke `dec.orientation()` on WebP (`image-webp` leaves `memory_limit` at
        // `usize::MAX`, so forged EXIF chunk headers trigger ~4 GiB allocations); use the
        // pre-validated bounded EXIF orientation parsed directly from the RIFF container (C-1-p001).
        let orient = if let Some(ref info) = webp_info {
            info.orientation
        } else {
            dec.orientation().ok()
        };
        let orient_copy = matches!(orient, Some(o) if o != Orientation::NoTransforms);
        // Security (X-146712434f) + 12 MP phone photo compatibility:
        // Reject decoded images exceeding `MAX_RASTER_DECODED_BYTES` (64 MiB), AND account for
        // BOTH decoder internal working buffers (`image-webp` animated canvas/frame & VP8L/ALPH
        // buffers, `GifDecoder` sub-frame buffer, `JpegDecoder.input` copy + `zune-jpeg`
        // full-frame `i16` MCU buffers for progressive / multi-scan baseline JPEGs) and
        // post-decode `apply_orientation` rotation copy + bounded thumbnail output buffer
        // (~8 MiB, since `resize_and_encode_webp` downscales directly via integer box filtering
        // with ZERO full-resolution `Rgba8` or `Rgba32F` intermediate copy!). This allows
        // standard 12 MP (`4032x3024` Rgb8 = 34.9 MiB, 77.8 MiB with EXIF Rotate90, ~75 MiB
        // 4:2:0 progressive) phone photos while keeping true peak transient memory strictly
        // capped at `MAX_RASTER_WORKING_BYTES` (96 MiB).
        if decoded_bytes == 0 || decoded_bytes > MAX_RASTER_DECODED_BYTES {
            return None;
        }
        let remaining_decode_budget = MAX_RASTER_WORKING_BYTES
            .saturating_sub(decoded_bytes)
            .saturating_sub(8 * 1024 * 1024);
        // For GIF, `gif 0.14.2::PixelConverter::fill_buffer` resizes an internal 1/4-frame
        // `buffer` outside `gif::MemoryLimit` alongside `GifDecoder`'s optional sub-frame
        // `frame_buffer` (`dec_lim.max_alloc`). Cap `gif_frame_budget` at 4/5 of remaining
        // budget so `frame_buffer + 1/4 PixelConverter::buffer` never exceeds the cap, while
        // always budgeting at least `decoded_bytes.div_ceil(4)` for full-frame non-interlaced GIFs.
        let gif_frame_budget = if format == Some(ImageFormat::Gif) {
            decoded_bytes.min(remaining_decode_budget.saturating_mul(4) / 5)
        } else {
            0
        };
        let decoder_extra_bytes = if let Some(ref info) = webp_info {
            webp_decoder_extra_bytes(info, px)
        } else if let Some(ref info) = jpeg_info {
            jpeg_decoder_extra_bytes(info).saturating_add(bytes.len() as u64)
        } else if format == Some(ImageFormat::Gif) {
            gif_frame_budget
                .saturating_add(gif_frame_budget.div_ceil(4))
                .max(decoded_bytes.div_ceil(4))
        } else {
            0
        };
        let decode_peak = decoded_bytes.saturating_add(decoder_extra_bytes);
        let post_peak = decoded_bytes
            .saturating_mul(if orient_copy { 2 } else { 1 })
            .saturating_add(8 * 1024 * 1024);
        let working_bytes = decode_peak.max(post_peak);
        if working_bytes > MAX_RASTER_WORKING_BYTES {
            return None;
        }
        let mut dec_lim = img_limits(64);
        dec_lim.max_alloc = Some(if format == Some(ImageFormat::Gif) {
            gif_frame_budget
        } else {
            remaining_decode_budget
        });
        dec.set_limits(dec_lim).ok()?;
        let guard = if let Some(mut g) = pre_guard {
            if !g.try_grow(working_bytes) {
                return None;
            }
            g
        } else {
            try_reserve_raster_memory(working_bytes)?
        };
        let mut img = image::DynamicImage::from_decoder(dec).ok()?;
        if let Some(o) = orient { img.apply_orientation(o); }
        (img.width() > 0 && img.height() > 0).then_some((img, guard))
    };
    fn meta_from_decoded(img: &image::DynamicImage) -> Option<ImageMetadata> => {
        use image::GenericImageView as _;
        let (wu, hu) = (img.width(), img.height());
        if wu == 0 || hu == 0 {
            return None;
        }
        // X-146712434f: Sample <= 32x32 RGBA directly via `get_pixel` without converting the
        // entire full-resolution image to a transient Rgba8 buffer (zero full-frame copy).
        let (sw, sh) = if wu > 32 || hu > 32 {
            if wu >= hu {
                (32u32, ((u64::from(hu) * 32) / u64::from(wu)).clamp(1, 32) as u32)
            } else {
                (((u64::from(wu) * 32) / u64::from(hu)).clamp(1, 32) as u32, 32u32)
            }
        } else {
            (wu, hu)
        };
        let mut tiny_rgba = Vec::with_capacity((sw as usize) * (sh as usize) * 4);
        for ty in 0..sh {
            let sy = ((u64::from(ty) * u64::from(hu)) / u64::from(sh)).min(u64::from(hu - 1)) as u32;
            for tx in 0..sw {
                let sx = ((u64::from(tx) * u64::from(wu)) / u64::from(sw)).min(u64::from(wu - 1)) as u32;
                tiny_rgba.extend_from_slice(&img.get_pixel(sx, sy).0);
            }
        }
        let th = crate::thumbhash::rgba_to_thumb_hash(sw as usize, sh as usize, &tiny_rgba)
            .map(|r| base64::Engine::encode(&base64::engine::general_purpose::STANDARD, r));
        Some(img_meta(i32::try_from(wu).ok()?, i32::try_from(hu).ok()?, th))
    };
    pub fn compute_thumbnail_dims(w: u32, h: u32, max_dim: u32) -> (u32, u32) => {
        if w == 0 || h == 0 {
            return (w.max(1), h.max(1));
        }
        let target_long = max_dim.clamp(64, 2160);
        let longer = w.max(h);
        if longer <= target_long {
            return (w, h);
        }
        let mut scale = target_long as f64 / longer as f64;
        if target_long >= 560 {
            let shorter = w.min(h);
            let short_floor = (target_long / 2).min(shorter);
            if (shorter as f64 * scale) < short_floor as f64 {
                let long_cap = target_long.saturating_mul(2).min(longer);
                let boosted = short_floor as f64 / shorter as f64;
                let max_scale = long_cap as f64 / longer as f64;
                scale = boosted.min(max_scale).min(1.0);
            }
        }
        (
            ((w as f64 * scale).round() as u32).clamp(1, w),
            ((h as f64 * scale).round() as u32).clamp(1, h),
        )
    };
    /// Integer box-filter downscaler that allocates ONLY the `(tw, th)` thumbnail output buffer
    /// (<= 8 MiB) without creating a full-resolution `Rgba8` or `Rgba32F` intermediate copy of the
    /// source image (fixing X-146712434f while preserving 12 MP smartphone photo thumbnails).
    fn downscale_dynamic_image_bounded(
        img: &image::DynamicImage,
        tw: u32,
        th: u32,
    ) -> image::DynamicImage => {
        use image::GenericImageView as _;
        let (sw, sh) = (img.width(), img.height());
        let has_alpha = img.color().has_alpha();
        if let image::DynamicImage::ImageRgb8(src) = img {
            let mut out = image::RgbImage::new(tw, th);
            for dy in 0..th {
                let y0 = ((u64::from(dy) * u64::from(sh)) / u64::from(th)) as u32;
                let y1 = (((u64::from(dy + 1) * u64::from(sh)) / u64::from(th)) as u32)
                    .max(y0 + 1)
                    .min(sh);
                for dx in 0..tw {
                    let x0 = ((u64::from(dx) * u64::from(sw)) / u64::from(tw)) as u32;
                    let x1 = (((u64::from(dx + 1) * u64::from(sw)) / u64::from(tw)) as u32)
                        .max(x0 + 1)
                        .min(sw);
                    let (mut r, mut g, mut b, mut cnt) = (0u64, 0u64, 0u64, 0u64);
                    for sy in y0..y1 {
                        for sx in x0..x1 {
                            let p = src.get_pixel(sx, sy).0;
                            r += u64::from(p[0]);
                            g += u64::from(p[1]);
                            b += u64::from(p[2]);
                            cnt += 1;
                        }
                    }
                    out.put_pixel(dx, dy, image::Rgb([(r / cnt) as u8, (g / cnt) as u8, (b / cnt) as u8]));
                }
            }
            return image::DynamicImage::ImageRgb8(out);
        }
        if let image::DynamicImage::ImageRgba8(src) = img {
            let mut out = image::RgbaImage::new(tw, th);
            for dy in 0..th {
                let y0 = ((u64::from(dy) * u64::from(sh)) / u64::from(th)) as u32;
                let y1 = (((u64::from(dy + 1) * u64::from(sh)) / u64::from(th)) as u32)
                    .max(y0 + 1)
                    .min(sh);
                for dx in 0..tw {
                    let x0 = ((u64::from(dx) * u64::from(sw)) / u64::from(tw)) as u32;
                    let x1 = (((u64::from(dx + 1) * u64::from(sw)) / u64::from(tw)) as u32)
                        .max(x0 + 1)
                        .min(sw);
                    let (mut r, mut g, mut b, mut a, mut cnt) = (0u64, 0u64, 0u64, 0u64, 0u64);
                    for sy in y0..y1 {
                        for sx in x0..x1 {
                            let p = src.get_pixel(sx, sy).0;
                            r += u64::from(p[0]);
                            g += u64::from(p[1]);
                            b += u64::from(p[2]);
                            a += u64::from(p[3]);
                            cnt += 1;
                        }
                    }
                    out.put_pixel(
                        dx,
                        dy,
                        image::Rgba([(r / cnt) as u8, (g / cnt) as u8, (b / cnt) as u8, (a / cnt) as u8]),
                    );
                }
            }
            return image::DynamicImage::ImageRgba8(out);
        }
        if has_alpha {
            let mut out = image::RgbaImage::new(tw, th);
            for dy in 0..th {
                let y0 = ((u64::from(dy) * u64::from(sh)) / u64::from(th)) as u32;
                let y1 = (((u64::from(dy + 1) * u64::from(sh)) / u64::from(th)) as u32)
                    .max(y0 + 1)
                    .min(sh);
                for dx in 0..tw {
                    let x0 = ((u64::from(dx) * u64::from(sw)) / u64::from(tw)) as u32;
                    let x1 = (((u64::from(dx + 1) * u64::from(sw)) / u64::from(tw)) as u32)
                        .max(x0 + 1)
                        .min(sw);
                    let (mut r, mut g, mut b, mut a, mut cnt) = (0u64, 0u64, 0u64, 0u64, 0u64);
                    for sy in y0..y1 {
                        for sx in x0..x1 {
                            let p = img.get_pixel(sx, sy).0;
                            r += u64::from(p[0]);
                            g += u64::from(p[1]);
                            b += u64::from(p[2]);
                            a += u64::from(p[3]);
                            cnt += 1;
                        }
                    }
                    out.put_pixel(
                        dx,
                        dy,
                        image::Rgba([(r / cnt) as u8, (g / cnt) as u8, (b / cnt) as u8, (a / cnt) as u8]),
                    );
                }
            }
            image::DynamicImage::ImageRgba8(out)
        } else {
            let mut out = image::RgbImage::new(tw, th);
            for dy in 0..th {
                let y0 = ((u64::from(dy) * u64::from(sh)) / u64::from(th)) as u32;
                let y1 = (((u64::from(dy + 1) * u64::from(sh)) / u64::from(th)) as u32)
                    .max(y0 + 1)
                    .min(sh);
                for dx in 0..tw {
                    let x0 = ((u64::from(dx) * u64::from(sw)) / u64::from(tw)) as u32;
                    let x1 = (((u64::from(dx + 1) * u64::from(sw)) / u64::from(tw)) as u32)
                        .max(x0 + 1)
                        .min(sw);
                    let (mut r, mut g, mut b, mut cnt) = (0u64, 0u64, 0u64, 0u64);
                    for sy in y0..y1 {
                        for sx in x0..x1 {
                            let p = img.get_pixel(sx, sy).0;
                            r += u64::from(p[0]);
                            g += u64::from(p[1]);
                            b += u64::from(p[2]);
                            cnt += 1;
                        }
                    }
                    out.put_pixel(dx, dy, image::Rgb([(r / cnt) as u8, (g / cnt) as u8, (b / cnt) as u8]));
                }
            }
            image::DynamicImage::ImageRgb8(out)
        }
    };
    fn resize_and_encode_webp(img: image::DynamicImage, max_dim: u32) -> Option<Vec<u8>> => {
        use std::io::Cursor;
        let (tw, th) = compute_thumbnail_dims(img.width(), img.height(), max_dim);
        let im = if tw < img.width() || th < img.height() {
            downscale_dynamic_image_bounded(&img, tw, th)
        } else {
            img
        };
        let mut out = Cursor::new(Vec::new());
        if im.write_to(&mut out, image::ImageFormat::WebP).is_ok() { return Some(out.into_inner()); }
        let mut fb = Cursor::new(Vec::new());
        let conv = if im.color().has_alpha() { image::DynamicImage::ImageRgba8(im.to_rgba8()) } else { image::DynamicImage::ImageRgb8(im.to_rgb8()) };
        conv.write_to(&mut fb, image::ImageFormat::WebP).ok()?;
        Some(fb.into_inner())
    };
}

afns! {
    pub async fn default_workspace_for_user(p: &PgPool, uid: Uuid) -> ApiResult<Uuid> => qso!(p, SQL_DEF_WS, uid)?.ok_or(ApiError::Forbidden);
    pub async fn ensure_workspace_member(p: &PgPool, ws: Uuid, uid: Uuid) -> ApiResult<()> => qso!(p, SQL_WS_MEM, ws, uid)?.map(|_: i32| ()).ok_or(ApiError::Forbidden);
    pub(crate) async fn validate_avatar_file_in_tx(tx: &mut PgTx<'_>, fid: Uuid, uid: Uuid) -> ApiResult<StoredFile> => validate_avatar_file_with_max_in_tx(tx, fid, uid, MAX_AVATAR_SIZE).await;
    pub async fn release_upload(p: &PgPool, fid: Uuid, l: Uuid) -> ApiResult<()> => qx!(p, SQL_REL_UP, fid, l).map(|_| ()).map_err(Into::into);
    pub async fn heartbeat_upload_lease(p: &PgPool, fid: Uuid, l: Uuid) -> ApiResult<bool> => Ok(qo!(p, SQL_HB_UP, fid, l)?.is_some());
    pub async fn finish_upload(p: &PgPool, fid: Uuid, uid: Uuid, l: Uuid, sz: i64, cs: &str) -> ApiResult<()> => finish_upload_with_image_meta(p, fid, uid, l, sz, cs, None).await;
    pub(crate) async fn cancel_storage_object_cleanup(p: &PgPool, id: Uuid) -> ApiResult<()> => qx!(p, SQL_CAN_GC, id).map(|_| ()).map_err(Into::into);
    pub async fn cleanup_stale_spool_files(p: &PgPool, dir: &Path, age: StdDuration) -> Res<usize> => cleanup_spool_inner(p, dir, None, age, false).await;
    pub async fn cleanup_stale_spool_files_for_state(s: &AppState, age: StdDuration) -> Res<usize> => cleanup_spool_inner(&s.db, &s.files_dir, Some(&s.spool_budget), age, false).await;
    pub async fn cleanup_stale_spool_files_on_startup(s: &AppState, age: StdDuration) -> Res<usize> => cleanup_spool_inner(&s.db, &s.files_dir, Some(&s.spool_budget), age, true).await;
    pub async fn list_workspace_files(p: &PgPool, ws: Uuid, uid: Uuid) -> ApiResult<Vec<FileDto>> => list_workspace_files_filtered(p, ws, uid, &WorkspaceFileFilter::default()).await;
    pub async fn enforce_workspace_upload_quotas(p: &PgPool, ws: Uuid, sz: i64, pl: &PlansDomainConfig, gmax: i64) -> ApiResult<()> => { let mut tx = p.begin().await?; enforce_quotas_tx(&mut tx, ws, sz, pl, gmax, 100).await?; tx.commit().await.map_err(Into::into) };
    #[allow(dead_code)]
    pub async fn avatar_file_for_user(p: &PgPool, fid: Uuid, uid: Uuid) -> ApiResult<StoredFile> => { let mut tx = p.begin().await?; let f = validate_avatar_file_in_tx(&mut tx, fid, uid).await?; tx.commit().await?; Ok(f) };
    pub async fn backfill_image_metadata(p: &PgPool, fid: Uuid, meta: &ImageMetadata) => if meta.width > 0 && meta.height > 0 { let _ = qx!(p, "UPDATE files SET image_width = $2, image_height = $3, thumbhash = COALESCE($4, thumbhash) WHERE id = $1 AND (image_width IS NULL OR image_height IS NULL OR thumbhash IS NULL)", fid, meta.width, meta.height, meta.thumbhash.as_deref().filter(|v| !v.is_empty())); };
    pub async fn backfill_video_thumbnail_metadata(p: &PgPool, fid: Uuid, meta: &ImageMetadata) => if meta.width > 0 && meta.height > 0 { let _ = qx!(p, "UPDATE files SET image_width = COALESCE(image_width, $2), image_height = COALESCE(image_height, $3), thumbhash = COALESCE(thumbhash, $4) WHERE id = $1 AND (image_width IS NULL OR image_height IS NULL OR thumbhash IS NULL)", fid, meta.width, meta.height, meta.thumbhash.as_deref().filter(|v| !v.is_empty())); };
    pub async fn is_object_key_shared_with_other_user_or_non_video(p: &PgPool, object_key: &str, loc: &FileStorageLocation, uploader_id: Uuid) -> Result<bool, sqlx::Error> => qs1!(p, "SELECT EXISTS(SELECT 1 FROM files WHERE object_key = $1 AND storage_backend IS NOT DISTINCT FROM $2 AND storage_endpoint IS NOT DISTINCT FROM $3 AND storage_bucket IS NOT DISTINCT FROM $4 AND (uploader_id <> $5 OR is_integration_upload OR lower(split_part(mime, ';', 1)) NOT LIKE 'video/%'))", object_key, &loc.backend, &loc.endpoint, &loc.bucket, uploader_id);
    pub(crate) async fn is_object_key_referenced_excluding_reclaimed_file(p: &PgPool, object_key: &str, loc: &FileStorageLocation, reclaimed_file_id: Uuid) -> Result<bool, sqlx::Error> => qs1!(p, "SELECT EXISTS(SELECT 1 FROM files WHERE object_key = $1 AND storage_backend IS NOT DISTINCT FROM $2 AND storage_endpoint IS NOT DISTINCT FROM $3 AND storage_bucket IS NOT DISTINCT FROM $4 AND (uploaded_at IS NOT NULL OR id <> $5 OR upload_lease IS NOT NULL OR upload_started_at IS NOT NULL))", object_key, &loc.backend, &loc.endpoint, &loc.bucket, reclaimed_file_id);
    pub async fn backfill_image_metadata_for_object_key(p: &PgPool, ws: Uuid, object_key: &str, loc: &FileStorageLocation, mime: &str, meta: &ImageMetadata) => {
        if meta.width <= 0 || meta.height <= 0 { return; }
        let th = meta.thumbhash.as_deref().filter(|v| !v.is_empty());
        let is_vid = is_video_thumbnail_mime(mime);
        let is_ras = !is_vid && is_raster_thumbnail_mime(mime);
        if is_vid {
            let _ = qb!(sqlx::query("UPDATE files SET image_width = COALESCE(image_width, $2), image_height = COALESCE(image_height, $3), thumbhash = COALESCE(thumbhash, $4) WHERE workspace_id = $1 AND object_key = $5 AND storage_backend IS NOT DISTINCT FROM $6 AND storage_endpoint IS NOT DISTINCT FROM $7 AND storage_bucket IS NOT DISTINCT FROM $8 AND uploaded_at IS NOT NULL AND lower(split_part(mime, ';', 1)) LIKE 'video/%' AND (image_width IS NULL OR image_height IS NULL OR thumbhash IS NULL)"), ws, meta.width, meta.height, th, object_key, &loc.backend, &loc.endpoint, &loc.bucket).execute(p).await;
        } else if is_ras {
            let _ = qb!(sqlx::query("UPDATE files SET image_width = COALESCE(image_width, $2), image_height = COALESCE(image_height, $3), thumbhash = COALESCE(thumbhash, $4) WHERE workspace_id = $1 AND object_key = $5 AND storage_backend IS NOT DISTINCT FROM $6 AND storage_endpoint IS NOT DISTINCT FROM $7 AND storage_bucket IS NOT DISTINCT FROM $8 AND uploaded_at IS NOT NULL AND lower(trim(mime)) IN ('image/png', 'image/jpeg', 'image/jpg', 'image/gif', 'image/webp', 'image/bmp') AND (image_width IS NULL OR image_height IS NULL OR thumbhash IS NULL)"), ws, meta.width, meta.height, th, object_key, &loc.backend, &loc.endpoint, &loc.bucket).execute(p).await;
        }
    };
    pub(crate) async fn lock_storage_object_ref_tx(tx: &mut PgTx<'_>, object_key: &str, loc: &FileStorageLocation) -> Result<(), sqlx::Error> => qx!(&mut **tx, "SELECT pg_advisory_xact_lock(hashtext('oarchat_obj_ref'), hashtext($1))", storage_object_ref_lock_key(object_key, loc)).map(|_| ());
    pub(crate) async fn is_object_key_referenced_in_files_tx(tx: &mut PgTx<'_>, object_key: &str, loc: &FileStorageLocation) -> Result<bool, sqlx::Error> => qs1!(&mut **tx, "SELECT EXISTS(SELECT 1 FROM files WHERE object_key = $1 AND storage_backend IS NOT DISTINCT FROM $2 AND storage_endpoint IS NOT DISTINCT FROM $3 AND storage_bucket IS NOT DISTINCT FROM $4)", object_key, &loc.backend, &loc.endpoint, &loc.bucket);
    pub(crate) async fn is_object_key_referenced_in_files(p: &PgPool, object_key: &str, loc: &FileStorageLocation) -> Result<bool, sqlx::Error> => qs1!(p, "SELECT EXISTS(SELECT 1 FROM files WHERE object_key = $1 AND storage_backend IS NOT DISTINCT FROM $2 AND storage_endpoint IS NOT DISTINCT FROM $3 AND storage_bucket IS NOT DISTINCT FROM $4)", object_key, &loc.backend, &loc.endpoint, &loc.bucket);
    pub(crate) async fn is_file_referenced(tx: &mut PgTx<'_>, fid: Uuid, ws: Uuid) -> Result<bool, sqlx::Error> => Ok(qso!(&mut **tx, "SELECT 1 WHERE EXISTS (SELECT 1 FROM users u WHERE u.avatar_file_id = $1) OR EXISTS (SELECT 1 FROM workspace_bots b WHERE b.avatar_file_id = $1 AND b.revoked_at IS NULL) OR EXISTS (SELECT 1 FROM messages m JOIN channels c ON c.id = m.channel_id WHERE c.workspace_id = $2 AND m.deleted_at IS NULL AND (m.parent_id IS NULL OR EXISTS (SELECT 1 FROM messages pm WHERE pm.id = m.parent_id AND pm.deleted_at IS NULL)) AND (m.body -> 'attachments') @> jsonb_build_array(jsonb_build_object('file_id', $1::text)))", fid, ws)?.map(|_: i32| ()).is_some());
    pub(crate) async fn enqueue_deleted_storage_object_if_unreferenced(tx: &mut PgTx<'_>, f: &StoredFile) -> ApiResult<bool> => {
        if is_object_key_referenced_in_files_tx(tx, &f.object_key, &f.storage_location).await? {
            return Ok(false);
        }
        enqueue_deleted_storage_object(tx, f).await?;
        Ok(true)
    };
    async fn del_and_enqueue_tx(tx: &mut PgTx<'_>, f: &StoredFile) -> ApiResult<()> => {
        lock_storage_object_ref_tx(tx, &f.object_key, &f.storage_location).await?;
        qx!(&mut **tx, "DELETE FROM files WHERE id = $1", f.id)?;
        let _ = enqueue_deleted_storage_object_if_unreferenced(tx, f).await?;
        Ok(())
    };
    async fn enqueue_deleted_object_key_tx(
        tx: &mut PgTx<'_>,
        fid: Uuid,
        object_key: &str,
        l: &FileStorageLocation,
        presign_expires_at: Option<UtcDt>,
    ) -> ApiResult<()> => {
        qb!(sqlx::query("INSERT INTO deleted_storage_objects (id, file_id, object_key, storage_backend, storage_endpoint, storage_bucket) VALUES ($1, $2, $3, $4, $5, $6)"), Uuid::new_v4(), fid, object_key, &l.backend, &l.endpoint, &l.bucket).execute(&mut **tx).await?;
        // X-06671c02cc: If a direct-upload presigned PUT URL could still be valid, schedule a
        // second deletion after `presign_expires_at` (+30s skew margin) so a late PUT cannot
        // recreate an orphaned object after the immediate cleanup already ran.
        if let Some(exp) = presign_expires_at
            && exp > Utc::now()
        {
            let post_expiry = exp + Duration::seconds(30);
            qb!(sqlx::query("INSERT INTO deleted_storage_objects (id, file_id, object_key, storage_backend, storage_endpoint, storage_bucket, not_before) VALUES ($1, $2, $3, $4, $5, $6, $7)"), Uuid::new_v4(), fid, object_key, &l.backend, &l.endpoint, &l.bucket, post_expiry).execute(&mut **tx).await?;
        }
        Ok(())
    };
    pub(crate) async fn enqueue_deleted_storage_object(tx: &mut PgTx<'_>, f: &StoredFile) -> ApiResult<()> => {
        enqueue_deleted_object_key_tx(tx, f.id, &f.object_key, &f.storage_location, Some(f.presign_expires_at)).await
    };
    pub(crate) async fn enqueue_storage_object_cleanup(p: &PgPool, fid: Uuid, key: &str, l: &FileStorageLocation, delay: StdDuration) -> ApiResult<Uuid> => { let id = Uuid::new_v4(); qb!(sqlx::query("INSERT INTO deleted_storage_objects (id, file_id, object_key, storage_backend, storage_endpoint, storage_bucket, not_before) VALUES ($1, $2, $3, $4, $5, $6, now() + ($7::double precision * interval '1 second'))"), id, fid, key, &l.backend, &l.endpoint, &l.bucket, delay.as_secs_f64()).execute(p).await?; Ok(id) };
    async fn fail_deleted_obj(p: &PgPool, id: Uuid, err: &str) -> Result<(), sqlx::Error> => qx!(p, "UPDATE deleted_storage_objects SET attempts = attempts + 1, last_error = $2 WHERE id = $1 AND completed_at IS NULL", id, err.chars().take(500).collect::<String>()).map(|_| ());
    async fn claim_stale_upload_rows(p: &PgPool) -> Result<Vec<PgRow>, sqlx::Error> => qa!(p, "WITH expired AS (SELECT id, object_key, storage_backend, storage_endpoint, storage_bucket FROM files WHERE uploaded_at IS NULL AND ((upload_started_at IS NOT NULL AND upload_started_at <= now() - interval '5 minutes') OR (upload_started_at IS NULL AND upload_lease IS NOT NULL AND presign_expires_at <= now())) ORDER BY COALESCE(upload_started_at, presign_expires_at) ASC LIMIT 200 FOR UPDATE SKIP LOCKED) UPDATE files f SET upload_started_at = NULL, upload_lease = NULL, needs_upload_reconcile = false FROM expired e WHERE f.id = e.id RETURNING f.id, e.object_key, e.storage_backend, e.storage_endpoint, e.storage_bucket");
    async fn finish_stale_row(p: &PgPool, fid: Uuid, key: &str, ok: bool) -> Result<usize, sqlx::Error> => if ok { let _ = qx!(p, "DELETE FROM files WHERE id = $1 AND uploaded_at IS NULL AND upload_started_at IS NULL AND upload_lease IS NULL AND presign_expires_at <= now()", fid); Ok(1) } else { qx!(p, "UPDATE files SET upload_started_at = now() - interval '6 minutes', upload_lease = NULL WHERE id = $1 AND uploaded_at IS NULL AND upload_started_at IS NULL AND upload_lease IS NULL AND object_key = $2", fid, key).map(|_| 0) };
    async fn purge_expired_unclaimed_presigns(p: &PgPool) -> Result<usize, sqlx::Error> => {
        let count: i64 = qs1!(
            p,
            "WITH victim AS (
                 SELECT id, object_key, storage_backend, storage_endpoint, storage_bucket
                 FROM files
                 WHERE uploaded_at IS NULL
                   AND upload_started_at IS NULL
                   AND upload_lease IS NULL
                   AND presign_expires_at <= now()
                 ORDER BY presign_expires_at ASC
                 LIMIT 500
                 FOR UPDATE SKIP LOCKED
             ),
             removed AS (
                 DELETE FROM files f
                 USING victim v
                 WHERE f.id = v.id
                 RETURNING v.id, v.object_key, v.storage_backend, v.storage_endpoint, v.storage_bucket
             ),
             queued AS (
                 INSERT INTO deleted_storage_objects (id, file_id, object_key, storage_backend, storage_endpoint, storage_bucket)
                 SELECT gen_random_uuid(), r.id, r.object_key, r.storage_backend, r.storage_endpoint, r.storage_bucket
                 FROM removed r
                 WHERE r.object_key <> r.id::text OR COALESCE(r.storage_backend, '') = 's3'
             )
             SELECT count(*)::bigint FROM removed"
        )?;
        Ok(usize::try_from(count.max(0)).unwrap_or(0))
    };
    async fn claim_stale_notebook_blob_rows(p: &PgPool) -> Result<Vec<PgRow>, sqlx::Error> => qa!(p, "WITH expired AS (SELECT id, object_key, storage_backend, storage_endpoint, storage_bucket FROM notebook_blobs WHERE uploaded_at IS NULL AND ((upload_started_at IS NOT NULL AND upload_started_at <= now() - interval '5 minutes') OR (upload_started_at IS NULL AND upload_lease IS NOT NULL AND presign_expires_at <= now())) ORDER BY COALESCE(upload_started_at, presign_expires_at) ASC LIMIT 200 FOR UPDATE SKIP LOCKED) UPDATE notebook_blobs b SET upload_started_at = NULL, upload_lease = NULL FROM expired e WHERE b.id = e.id RETURNING b.id, e.object_key, e.storage_backend, e.storage_endpoint, e.storage_bucket");
    async fn finish_stale_notebook_blob_row(p: &PgPool, bid: Uuid, key: &str, ok: bool) -> Result<usize, sqlx::Error> => if ok { let _ = qx!(p, "DELETE FROM notebook_blobs WHERE id = $1 AND uploaded_at IS NULL AND upload_started_at IS NULL AND upload_lease IS NULL AND presign_expires_at <= now()", bid); Ok(1) } else { qx!(p, "UPDATE notebook_blobs SET upload_started_at = now() - interval '6 minutes', upload_lease = NULL WHERE id = $1 AND uploaded_at IS NULL AND upload_started_at IS NULL AND upload_lease IS NULL AND object_key = $2", bid, key).map(|_| 0) };
    async fn purge_expired_unclaimed_notebook_blobs(p: &PgPool) -> Result<usize, sqlx::Error> => Ok(qx!(p, "DELETE FROM notebook_blobs WHERE id IN (SELECT id FROM notebook_blobs WHERE uploaded_at IS NULL AND upload_started_at IS NULL AND upload_lease IS NULL AND presign_expires_at <= now() ORDER BY presign_expires_at ASC LIMIT 500 FOR UPDATE SKIP LOCKED)")?.rows_affected() as usize);
    async fn purge_expired_notebook_tombstones(p: &PgPool) -> Result<usize, sqlx::Error> => Ok(qx!(p, "DELETE FROM notebook_note_tombstones WHERE id IN (SELECT id FROM notebook_note_tombstones WHERE created_at < now() - interval '90 days' ORDER BY created_at ASC LIMIT 1000 FOR UPDATE SKIP LOCKED)")?.rows_affected() as usize);
    async fn purge_expired_orphan_support_attachments(p: &PgPool) -> Result<usize, sqlx::Error> => {
        let count: i64 = qs1!(
            p,
            "WITH victim AS (
                 SELECT id, storage_key, storage_backend, storage_endpoint, storage_bucket
                 FROM support_attachments
                 WHERE message_id IS NULL
                   AND created_at < now() - interval '1 hour'
                 ORDER BY created_at ASC
                 LIMIT 500
                 FOR UPDATE SKIP LOCKED
             ),
             removed AS (
                 DELETE FROM support_attachments sa
                 USING victim v
                 WHERE sa.id = v.id
                 RETURNING v.id, v.storage_key, v.storage_backend, v.storage_endpoint, v.storage_bucket
             ),
             queued AS (
                 INSERT INTO deleted_storage_objects (id, file_id, object_key, storage_backend, storage_endpoint, storage_bucket)
                 SELECT gen_random_uuid(), r.id, r.storage_key, r.storage_backend, r.storage_endpoint, r.storage_bucket
                 FROM removed r
             )
             SELECT count(*)::bigint FROM removed"
        )?;
        Ok(usize::try_from(count.max(0)).unwrap_or(0))
    };
    pub async fn all_object_keys(p: &PgPool) -> Res<Vec<String>> => Ok(qa!(p, "SELECT DISTINCT object_key FROM files")?.into_iter().flat_map(|r| { let k: String = r.get(0); [thumbnail_object_key(&k), k] }).collect());
    pub async fn reconcile_uploaded_files(p: &PgPool, st: &dyn Storage) -> Res<usize> => { let mut n = 0; for r in qa!(p, SQL_RECONCILE)? { n += usize::from(reconcile_row(p, st, &r).await?); } Ok(n) };
    pub async fn reconcile_uploaded_files_for_state(state: &AppState) -> Res<usize> => { let mut n = 0; for r in qa!(&state.db, SQL_RECONCILE)? { if let Some(st) = state.try_storage_for_location(&loc_from_row(&r)) { n += usize::from(reconcile_row(&state.db, st.as_ref(), &r).await?); } } Ok(n) };
    pub async fn cleanup_stale_uploads(p: &PgPool, st: &dyn Storage) -> Res<usize> => {
        let mut n = 0;
        for r in claim_stale_upload_rows(p).await? { let (fid, key): (Uuid, String) = (r.get("id"), r.get("object_key")); n += finish_stale_row(p, fid, &key, st.delete(&key).await.is_ok()).await?; }
        n += purge_expired_unclaimed_presigns(p).await?;
        for r in claim_stale_notebook_blob_rows(p).await? { let (bid, key): (Uuid, String) = (r.get("id"), r.get("object_key")); n += finish_stale_notebook_blob_row(p, bid, &key, st.delete(&key).await.is_ok()).await?; }
        n += purge_expired_unclaimed_notebook_blobs(p).await?;
        let _ = purge_expired_notebook_tombstones(p).await;
        n += purge_expired_orphan_support_attachments(p).await?;
        Ok(n)
    };
    pub async fn cleanup_stale_uploads_for_state(state: &AppState) -> Res<usize> => {
        let mut n = 0;
        for r in claim_stale_upload_rows(&state.db).await? {
            let (fid, key): (Uuid, String) = (r.get("id"), r.get("object_key"));
            let ok = match state.try_storage_for_location(&loc_from_row(&r)) { Some(st) => st.delete(&key).await.is_ok(), None => false };
            n += finish_stale_row(&state.db, fid, &key, ok).await?;
        }
        n += purge_expired_unclaimed_presigns(&state.db).await?;
        for r in claim_stale_notebook_blob_rows(&state.db).await? {
            let (bid, key): (Uuid, String) = (r.get("id"), r.get("object_key"));
            let ok = match state.try_storage_for_location(&loc_from_row(&r)) { Some(st) => st.delete(&key).await.is_ok(), None => false };
            n += finish_stale_notebook_blob_row(&state.db, bid, &key, ok).await?;
        }
        n += purge_expired_unclaimed_notebook_blobs(&state.db).await?;
        let _ = purge_expired_notebook_tombstones(&state.db).await;
        n += purge_expired_orphan_support_attachments(&state.db).await?;
        Ok(n)
    };
    pub(crate) async fn lock_workspace_for_storage_quota_tx(tx: &mut PgTx<'_>, ws: Uuid) -> ApiResult<()> => {
        let susp: Option<Option<UtcDt>> = qso!(&mut **tx, "SELECT suspended_at FROM workspaces WHERE id = $1 FOR NO KEY UPDATE", ws)?;
        err_if! { !matches!(susp, Some(None)) => ApiError::Forbidden; }
        crate::billing::ensure_workspace_writable_in_tx(tx, ws).await?;
        Ok(())
    };
    pub(crate) async fn check_storage_delta_within_quota_tx(tx: &mut PgTx<'_>, ws: Uuid, delta_bytes: i64, pl: &PlansDomainConfig, gmax: i64, pgb: i64) -> ApiResult<i64> => {
        let eff = match qo!(&mut **tx, "SELECT plan_tier, storage_quota_bytes, max_upload_bytes, extra_storage_packs, lifecycle_status FROM workspace_quotas WHERE workspace_id = $1", ws)? {
            Some(r) => crate::billing::effective_workspace_quota_limits(
                &r.get::<String, _>(0),
                &r.get::<String, _>(4),
                pl,
                None,
                r.get::<Option<i64>, _>(1),
                r.get::<Option<i64>, _>(2),
                None,
                r.get::<i32, _>(3),
                pgb,
                gmax,
            ),
            None => crate::billing::effective_workspace_quota_limits("free", "active", pl, None, None, None, None, 0, pgb, gmax),
        };
        let (max_f, quota) = (eff.max_upload_bytes.min(gmax), eff.storage_quota_bytes);
        if delta_bytes > 0 {
            let used: i64 = qs1!(&mut **tx, "SELECT ((SELECT COALESCE(SUM(obj_size), 0)::bigint FROM (SELECT MAX(size) AS obj_size FROM files WHERE workspace_id = $1 AND (uploaded_at IS NOT NULL OR presign_expires_at > now() OR (upload_started_at IS NOT NULL AND upload_started_at > now() - interval '15 minutes')) GROUP BY object_key, COALESCE(storage_backend, ''), COALESCE(storage_endpoint, ''), COALESCE(storage_bucket, '')) dedup_files) + (SELECT COALESCE(SUM(size_bytes), 0)::bigint FROM notebook_blobs WHERE workspace_id = $1 AND (uploaded_at IS NOT NULL OR presign_expires_at > now())) + (SELECT COALESCE(SUM(content_size_bytes), 0)::bigint FROM notebook_notes WHERE workspace_id = $1) + (SELECT COALESCE(SUM(size_bytes), 0)::bigint FROM support_attachments WHERE workspace_id = $1))::bigint", ws)?;
            err_if! { used.saturating_add(delta_bytes) > quota => bad_err("storage_quota_exceeded", "工作区存储空间（含上传中预留配额）已达上限，请联系管理员扩容"); }
        }
        Ok(max_f)
    };
    #[allow(clippy::too_many_arguments)]
    pub async fn try_instant_reuse_file_with_quota(
        pool: &PgPool,
        storage: &dyn Storage,
        ws: Uuid,
        uid: Uuid,
        name: &str,
        mime: &str,
        sz: i64,
        cs: &str,
        plans: &PlansDomainConfig,
        gmax: i64,
        max_av: i64,
        pack_gb: i64,
        blocked: &[String],
        loc: &FileStorageLocation,
        purpose: &str,
    ) -> ApiResult<Option<InstantReusedFile>> => {
        if cs.len() != 64 || !cs.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Ok(None);
        }
        let purp = normalize_file_purpose(Some(purpose))?;
        validate_file_with_policy(name, mime, sz, gmax, blocked)?;
        let nm = normalize_mime(mime, name)?;
        if purp == FILE_PURPOSE_AVATAR {
            validate_avatar_metadata_with_max(&nm, sz, true, max_av)?;
        }
        let role: String = qso!(
            pool,
            "SELECT m.role FROM memberships m JOIN workspaces w ON w.id = m.workspace_id WHERE m.workspace_id = $1 AND m.user_id = $2 AND m.deactivated_at IS NULL AND w.suspended_at IS NULL",
            ws,
            uid
        )?
        .ok_or(ApiError::Forbidden)?;
        // Enforce uploader/channel-member visibility for ALL workspace roles so members/admins
        // cannot probe or reuse files from private channels or DMs they cannot access, and guests
        // / non-owners cannot reuse files referenced only by `internal_only` notes or private reminders.
        let candidates = qb!(
            sqlx::query("SELECT f.id, f.object_key, f.mime FROM files f WHERE f.workspace_id = $1 AND f.checksum = $2 AND f.size = $3 AND f.purpose = $4 AND f.uploaded_at IS NOT NULL AND f.storage_backend IS NOT DISTINCT FROM $5 AND f.storage_endpoint IS NOT DISTINCT FROM $6 AND f.storage_bucket IS NOT DISTINCT FROM $7 AND ((f.uploader_id = $8 AND NOT f.is_integration_upload AND NOT EXISTS (SELECT 1 FROM messages m_any JOIN channels c_any ON c_any.id = m_any.channel_id WHERE c_any.workspace_id = f.workspace_id AND m_any.deleted_at IS NULL AND (m_any.parent_id IS NULL OR EXISTS (SELECT 1 FROM messages pm_any WHERE pm_any.id = m_any.parent_id AND pm_any.deleted_at IS NULL)) AND (m_any.body -> 'attachments') @> jsonb_build_array(jsonb_build_object('file_id', f.id::text)))) OR EXISTS (SELECT 1 FROM messages m JOIN channels c ON c.id = m.channel_id JOIN channel_members cm ON cm.channel_id = m.channel_id AND cm.user_id = $8 WHERE c.workspace_id = f.workspace_id AND m.deleted_at IS NULL AND m.seq > cm.cleared_before_seq AND ($9 <> 'guest' OR COALESCE((m.body ->> 'internal_only')::boolean, false) = false) AND (m.body ->> 'only_visible_to_user_id' IS NULL OR m.body ->> 'only_visible_to_user_id' = $8::text) AND (m.parent_id IS NULL OR EXISTS (SELECT 1 FROM messages pm WHERE pm.id = m.parent_id AND pm.deleted_at IS NULL AND pm.seq > cm.cleared_before_seq AND ($9 <> 'guest' OR COALESCE((pm.body ->> 'internal_only')::boolean, false) = false) AND (pm.body ->> 'only_visible_to_user_id' IS NULL OR pm.body ->> 'only_visible_to_user_id' = $8::text))) AND (m.body -> 'attachments') @> jsonb_build_array(jsonb_build_object('file_id', f.id::text)))) ORDER BY (f.thumbhash IS NOT NULL) DESC, (f.image_width IS NOT NULL) DESC, f.uploaded_at DESC LIMIT 5"),
            ws, cs, sz, purp, &loc.backend, &loc.endpoint, &loc.bucket, uid, &role
        )
        .fetch_all(pool)
        .await?;
        if candidates.is_empty() {
            return Ok(None);
        }
        let target_family = media_thumbnail_family(&nm);
        for cand in candidates {
            let (cand_id, cand_key, cand_mime): (Uuid, String, String) = (
                cand.get("id"),
                cand.get("object_key"),
                cand.get("mime"),
            );
            // Enforce MIME/media-family compatibility so `video/*` can never reuse `image/*`
            // (or vice versa) and share `{object_key}-thumb` across incompatible media types.
            if media_thumbnail_family(&cand_mime) != target_family {
                continue;
            }
            if !storage.exists(&cand_key).await.unwrap_or(false) {
                continue;
            }
            let has_thumbnail = if target_family.is_some() {
                storage
                    .exists(&thumbnail_object_key(&cand_key))
                    .await
                    .unwrap_or(false)
            } else {
                false
            };

            let mut tx = pool.begin().await?;
            lock_workspace_for_storage_quota_tx(&mut tx, ws).await?;
            let max_f =
                check_storage_delta_within_quota_tx(&mut tx, ws, 0, plans, gmax, pack_gb).await?;
            err_if! { sz > max_f => ApiError::PayloadTooLarge; }
            lock_workspace_memberships(&mut tx, ws, &[uid]).await?;
            lock_storage_object_ref_tx(&mut tx, &cand_key, loc).await?;
            // Ordinary SELECT (no `FOR SHARE`) after `lock_storage_object_ref_tx` avoids AB-BA
            // PostgreSQL deadlocks (`40P01`) against delete paths that lock `files FOR UPDATE`
            // before acquiring `lock_storage_object_ref_tx`.
            let Some(live_cand) = qb!(
                sqlx::query("SELECT mime, image_width, image_height, thumbhash FROM files WHERE id = $1 AND workspace_id = $2 AND object_key = $3 AND checksum = $4 AND size = $5 AND purpose = $6 AND uploaded_at IS NOT NULL AND storage_backend IS NOT DISTINCT FROM $7 AND storage_endpoint IS NOT DISTINCT FROM $8 AND storage_bucket IS NOT DISTINCT FROM $9"),
                cand_id, ws, &cand_key, cs, sz, purp, &loc.backend, &loc.endpoint, &loc.bucket
            )
            .fetch_optional(&mut *tx)
            .await? else {
                let _ = tx.rollback().await;
                continue;
            };
            let live_mime: String = live_cand.get("mime");
            if media_thumbnail_family(&live_mime) != target_family {
                let _ = tx.rollback().await;
                continue;
            }
            let live_family_ok = target_family.is_some();
            let (width, height) = if live_family_ok {
                live_cand
                    .get::<Option<i32>, _>("image_width")
                    .zip(live_cand.get::<Option<i32>, _>("image_height"))
                    .filter(|&(w, h)| w > 0 && h > 0)
                    .map_or((None, None), |(w, h)| (Some(w), Some(h)))
            } else {
                (None, None)
            };
            let thumbhash = if live_family_ok {
                live_cand
                    .get::<Option<String>, _>("thumbhash")
                    .filter(|v| !v.is_empty())
            } else {
                None
            };
            let new_id = Uuid::new_v4();
            let sql = format!("INSERT INTO files (id, workspace_id, uploader_id, object_key, name, mime, size, checksum, uploaded_at, presign_expires_at, storage_backend, storage_endpoint, storage_bucket, purpose, image_width, image_height, thumbhash) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, now(), now(), $9, $10, $11, $12, $13, $14, $15) RETURNING {FILE_COLS}");
            let row = qb!(
                sqlx::query(sqlx::AssertSqlSafe(sql)),
                new_id, ws, uid, &cand_key, name.trim(), &nm, sz, cs,
                &loc.backend, &loc.endpoint, &loc.bucket, purp,
                width, height, thumbhash.as_deref()
            )
            .fetch_one(&mut *tx)
            .await?;
            tx.commit().await?;
            return Ok(Some(InstantReusedFile {
                file: file_from_row(&row),
                width,
                height,
                thumbhash,
                has_thumbnail: has_thumbnail && live_family_ok,
            }));
        }
        Ok(None)
    };
    pub(crate) async fn enforce_quotas_tx(tx: &mut PgTx<'_>, ws: Uuid, sz: i64, pl: &PlansDomainConfig, gmax: i64, pgb: i64) -> ApiResult<()> => {
        lock_workspace_for_storage_quota_tx(tx, ws).await?;
        let max_f = check_storage_delta_within_quota_tx(tx, ws, sz, pl, gmax, pgb).await?;
        err_if! { sz > max_f => ApiError::PayloadTooLarge; }
        Ok(())
    };
    #[allow(clippy::too_many_arguments)]
    async fn insert_file_tx(tx: &mut PgTx<'_>, ids: (Uuid, Uuid, i64), txt: (&str, &str, &str), exp: UtcDt, loc: &FileStorageLocation, purp: &str, is_integration_upload: bool, uploaded_by_bot_id: Option<Uuid>) -> ApiResult<StoredFile> => {
        let (id, (ws, uid, sz), (n, m, cs)) = (Uuid::new_v4(), ids, txt);
        let sql = format!("INSERT INTO files (id, workspace_id, uploader_id, object_key, name, mime, size, checksum, presign_expires_at, storage_backend, storage_endpoint, storage_bucket, purpose, is_integration_upload, uploaded_by_bot_id) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15) RETURNING {FILE_COLS}");
        Ok(file_from_row(&qb!(sqlx::query(sqlx::AssertSqlSafe(sql)), id, ws, uid, id.to_string(), n.trim(), m, sz, cs, exp, &loc.backend, &loc.endpoint, &loc.bucket, purp, is_integration_upload, uploaded_by_bot_id).fetch_one(&mut **tx).await?))
    };
    #[allow(clippy::too_many_arguments)]
    async fn create_file_with_quota_origin(pool: &PgPool, ws: Uuid, uid: Uuid, name: &str, mime: &str, sz: i64, cs: &str, plans: &PlansDomainConfig, gmax: i64, max_av: i64, pack_gb: i64, blocked: &[String], ttl_min: i64, loc: &FileStorageLocation, purpose: &str, is_integration_upload: bool, uploaded_by_bot_id: Option<Uuid>) -> ApiResult<StoredFile> => {
        let purp = normalize_file_purpose(Some(purpose))?;
        validate_file_with_policy(name, mime, sz, gmax, blocked)?;
        let nm = normalize_mime(mime, name)?;
        if purp == FILE_PURPOSE_AVATAR { validate_avatar_metadata_with_max(&nm, sz, true, max_av)?; }
        let mut tx = pool.begin().await?;
        enforce_quotas_tx(&mut tx, ws, sz, plans, gmax, pack_gb).await?;
        sqlx::query(
            "SELECT pg_advisory_xact_lock(hashtext('oarchat_file_presign_ws'), hashtext($1::text))",
        )
        .bind(ws)
        .execute(&mut *tx)
        .await?;
        lock_workspace_memberships(&mut tx, ws, &[uid]).await?;
        let active_members: i64 = qs1!(
            &mut *tx,
            "SELECT count(*)::bigint FROM memberships WHERE workspace_id = $1 AND deactivated_at IS NULL",
            ws
        )?;
        let ws_pending_cap = active_members.saturating_mul(50).clamp(200, 2000);
        let (pending_user, pending_ws): (i64, i64) = sqlx::query_as(
            "SELECT count(*) FILTER (WHERE uploader_id = $2)::bigint, count(*)::bigint FROM files WHERE workspace_id = $1 AND uploaded_at IS NULL AND presign_expires_at > now() AND created_at > now() - interval '60 minutes'",
        )
        .bind(ws)
        .bind(uid)
        .fetch_one(&mut *tx)
        .await?;
        err_if! {
            pending_user >= 50 => bad_err("too_many_pending_uploads", "待上传文件数量过多，请先完成或等待过期后再试");
            pending_ws >= ws_pending_cap => bad_err("too_many_pending_uploads", "当前工作区待上传任务过多，请稍后再试");
        }
        let f = insert_file_tx(&mut tx, (ws, uid, sz), (name, &nm, cs), Utc::now() + Duration::minutes(ttl_min.clamp(1, 180)), loc, purp, is_integration_upload, uploaded_by_bot_id).await?;
        tx.commit().await?;
        Ok(f)
    };
    #[allow(clippy::too_many_arguments)]
    pub async fn create_file_with_quota(pool: &PgPool, ws: Uuid, uid: Uuid, name: &str, mime: &str, sz: i64, cs: &str, plans: &PlansDomainConfig, gmax: i64, max_av: i64, pack_gb: i64, blocked: &[String], ttl_min: i64, loc: &FileStorageLocation, purpose: &str) -> ApiResult<StoredFile> => {
        create_file_with_quota_origin(pool, ws, uid, name, mime, sz, cs, plans, gmax, max_av, pack_gb, blocked, ttl_min, loc, purpose, false, None).await
    };
    #[allow(clippy::too_many_arguments)]
    pub async fn create_integration_file_with_quota(pool: &PgPool, ws: Uuid, uid: Uuid, name: &str, mime: &str, sz: i64, cs: &str, plans: &PlansDomainConfig, gmax: i64, max_av: i64, pack_gb: i64, blocked: &[String], ttl_min: i64, loc: &FileStorageLocation, purpose: &str, uploaded_by_bot_id: Option<Uuid>) -> ApiResult<StoredFile> => {
        create_file_with_quota_origin(pool, ws, uid, name, mime, sz, cs, plans, gmax, max_av, pack_gb, blocked, ttl_min, loc, purpose, true, uploaded_by_bot_id).await
    };
    pub async fn create_file(p: &PgPool, ws: Uuid, uid: Uuid, n: &str, m: &str, sz: i64, cs: &str) -> ApiResult<StoredFile> => {
        let mut tx = p.begin().await?;
        lock_workspace_memberships(&mut tx, ws, &[uid]).await?;
        crate::billing::ensure_workspace_writable_in_tx(&mut tx, ws).await?;
        validate_file_metadata(n, m, sz)?;
        let f = insert_file_tx(&mut tx, (ws, uid, sz), (n, &normalize_mime(m, n)?, cs), presign_expiry(), &FileStorageLocation::default(), FILE_PURPOSE_ATTACHMENT, false, None).await?;
        tx.commit().await?;
        Ok(f)
    };
    async fn lock_uploader_tx(tx: &mut PgTx<'_>, fid: Uuid, uid: Uuid) -> Result<Option<Uuid>, ApiError> => match qso!(&mut **tx, "SELECT workspace_id FROM files WHERE id = $1 AND uploader_id = $2", fid, uid)? {
        Some(ws) => { lock_workspace_memberships(tx, ws, &[uid]).await?; Ok(Some(ws)) }
        None => Ok(None),
    };
    pub async fn prepare_direct_upload_lease(p: &PgPool, fid: Uuid, uid: Uuid, ttl_min: i64) -> ApiResult<StoredFile> => {
        let mut tx = p.begin().await?;
        let Some(ws) = lock_uploader_tx(&mut tx, fid, uid).await? else { let _ = tx.rollback().await; return Err(lease_lost_err()); };
        crate::billing::ensure_workspace_writable_in_tx(&mut tx, ws).await?;
        let Some(prev_row) = qo!(&mut *tx, "SELECT object_key, upload_lease, size, presign_expires_at, storage_backend, storage_endpoint, storage_bucket FROM files WHERE id = $1 AND uploader_id = $2 AND uploaded_at IS NULL FOR UPDATE", fid, uid)? else { let _ = tx.rollback().await; return Err(lease_lost_err()); };
        let (prev_k, prev_l, sz, prev_exp): (String, Option<Uuid>, i64, UtcDt) = (prev_row.get("object_key"), prev_row.get("upload_lease"), prev_row.get("size"), prev_row.get("presign_expires_at"));
        let prev_loc = loc_from_row(&prev_row);
        let (exp, lease) = (Utc::now() + Duration::seconds(direct_upload_window_secs(sz, ttl_min.clamp(1, 180) * 60)), Uuid::new_v4());
        let Some(row) = qo!(&mut *tx, sqlx::AssertSqlSafe(format!("UPDATE files SET upload_lease = $3, object_key = $4, presign_expires_at = GREATEST(presign_expires_at, $5) WHERE id = $1 AND uploader_id = $2 AND uploaded_at IS NULL AND upload_started_at IS NULL AND presign_expires_at > now() RETURNING {FILE_COLS}")), fid, uid, lease, format!("{fid}-{lease}"), exp)? else { let _ = tx.rollback().await; return Err(lease_lost_err()); };
        let mut f = file_from_row(&row);
        if prev_k != f.object_key && (prev_l.is_some() || prev_k != fid.to_string()) {
            enqueue_deleted_object_key_tx(&mut tx, fid, &prev_k, &prev_loc, Some(prev_exp)).await?;
            f.superseded_object_key = Some(prev_k);
        }
        tx.commit().await?;
        Ok(f)
    };
    pub async fn get_file_for_direct_complete(p: &PgPool, fid: Uuid, uid: Uuid, lease: Uuid) -> ApiResult<DirectCompleteFile> => {
        let row = qo!(p, sqlx::AssertSqlSafe(format!("SELECT {FILE_COLS}, image_width, image_height, thumbhash FROM files WHERE id = $1")), fid)?.ok_or(ApiError::NotFound)?;
        let file = file_from_row(&row);
        err_if! { file.uploader_id != uid => ApiError::Forbidden; }
        ensure_workspace_member(p, file.workspace_id, uid).await?;
        if file.uploaded_at.is_some() {
            err_if! { file.object_key != format!("{fid}-{lease}") => ApiError::conflict("file_already_uploaded", "文件已上传"); }
            let (width, height) = row.get::<Option<i32>, _>("image_width").zip(row.get::<Option<i32>, _>("image_height")).filter(|&(w, h)| w > 0 && h > 0).map_or((None, None), |(w, h)| (Some(w), Some(h)));
            return Ok(DirectCompleteFile::AlreadyCompleted { file, width, height, thumbhash: row.get::<Option<String>, _>("thumbhash").filter(|v| !v.is_empty()) });
        }
        err_if! {
            file.presign_expires_at <= Utc::now() => bad_err("upload_expired", "上传链接已过期，请重新选择文件");
            file.upload_started_at.is_some() => ApiError::conflict("upload_in_progress", "文件正在上传中，请稍候");
            file.upload_lease != Some(lease) => lease_lost_err();
        }
        Ok(DirectCompleteFile::Pending(file))
    };
    pub async fn claim_upload(p: &PgPool, fid: Uuid, uid: Uuid) -> ApiResult<StoredFile> => {
        let mut tx = p.begin().await?;
        let Some(ws) = lock_uploader_tx(&mut tx, fid, uid).await? else { let _ = tx.rollback().await; return Err(claim_upload_error(p, fid, uid).await); };
        crate::billing::ensure_workspace_writable_in_tx(&mut tx, ws).await?;
        let prev_row = qo!(&mut *tx, "SELECT object_key, upload_lease, presign_expires_at, storage_backend, storage_endpoint, storage_bucket FROM files WHERE id = $1 AND uploader_id = $2 AND uploaded_at IS NULL FOR UPDATE", fid, uid)?;
        let lease = Uuid::new_v4();
        let Some(row) = qo!(&mut *tx, sqlx::AssertSqlSafe(format!("UPDATE files SET upload_started_at = now(), upload_lease = $3, object_key = $4, needs_upload_reconcile = false WHERE id = $1 AND uploader_id = $2 AND uploaded_at IS NULL AND presign_expires_at > now() AND (upload_started_at IS NULL OR upload_started_at < now() - interval '5 minutes') RETURNING {FILE_COLS}")), fid, uid, lease, format!("{fid}-{lease}"))? else { let _ = tx.rollback().await; return Err(claim_upload_error(p, fid, uid).await); };
        let mut f = file_from_row(&row);
        if let Some(pr) = prev_row {
            let prev_k: String = pr.get("object_key");
            let prev_l: Option<Uuid> = pr.get("upload_lease");
            let prev_exp: UtcDt = pr.get("presign_expires_at");
            let prev_loc = loc_from_row(&pr);
            if prev_k != f.object_key {
                // X-86facafb49: Atomically record the superseded object key for durable cleanup
                // in the same transaction as key rotation so early returns can never orphan it.
                if prev_l.is_some() || prev_k != fid.to_string() {
                    enqueue_deleted_object_key_tx(&mut tx, fid, &prev_k, &prev_loc, Some(prev_exp)).await?;
                }
                f.superseded_object_key = Some(prev_k);
            }
        }
        tx.commit().await?;
        Ok(f)
    };
    async fn claim_upload_error(p: &PgPool, fid: Uuid, uid: Uuid) -> ApiError => {
        let f = match qo!(p, sqlx::AssertSqlSafe(format!("SELECT {FILE_COLS} FROM files WHERE id = $1")), fid) { Ok(Some(r)) => file_from_row(&r), Ok(None) => return ApiError::NotFound, Err(e) => return ApiError::Internal(e.into()) };
        if f.uploader_id != uid { return ApiError::Forbidden; }
        if let Err(e) = ensure_workspace_member(p, f.workspace_id, uid).await { return e; }
        if f.uploaded_at.is_some() { bad_err("file_already_uploaded", "文件已经上传") } else if f.presign_expires_at <= Utc::now() { bad_err("upload_expired", "上传链接已过期，请重新选择文件") } else { bad_err("upload_in_progress", "文件正在上传") }
    };
    pub async fn file_for_download(p: &PgPool, fid: Uuid, uid: Uuid) -> ApiResult<StoredFile> => {
        let row = qo!(p, "SELECT f.id, f.workspace_id, f.uploader_id, f.object_key, f.name, f.mime, f.size, f.checksum, f.uploaded_at, f.presign_expires_at, f.upload_started_at, f.upload_lease, f.storage_backend, f.storage_endpoint, f.storage_bucket, (fw.suspended_at IS NULL AND ((EXISTS (SELECT 1 FROM memberships wm WHERE wm.workspace_id = f.workspace_id AND wm.user_id = $2 AND wm.deactivated_at IS NULL AND ((f.uploader_id = $2 AND NOT f.is_integration_upload AND NOT EXISTS (SELECT 1 FROM messages m_any JOIN channels c_any ON c_any.id = m_any.channel_id WHERE c_any.workspace_id = f.workspace_id AND m_any.deleted_at IS NULL AND (m_any.parent_id IS NULL OR EXISTS (SELECT 1 FROM messages pm_any WHERE pm_any.id = m_any.parent_id AND pm_any.deleted_at IS NULL)) AND (m_any.body -> 'attachments') @> jsonb_build_array(jsonb_build_object('file_id', f.id::text)))) OR EXISTS (SELECT 1 FROM messages m JOIN channels c ON c.id = m.channel_id JOIN channel_members cm ON cm.channel_id = m.channel_id AND cm.user_id = $2 WHERE c.workspace_id = f.workspace_id AND m.deleted_at IS NULL AND m.seq > cm.cleared_before_seq AND (wm.role <> 'guest' OR COALESCE((m.body ->> 'internal_only')::boolean, false) = false) AND (m.body ->> 'only_visible_to_user_id' IS NULL OR m.body ->> 'only_visible_to_user_id' = $2::text) AND (m.parent_id IS NULL OR EXISTS (SELECT 1 FROM messages pm WHERE pm.id = m.parent_id AND pm.deleted_at IS NULL AND pm.seq > cm.cleared_before_seq AND (wm.role <> 'guest' OR COALESCE((pm.body ->> 'internal_only')::boolean, false) = false) AND (pm.body ->> 'only_visible_to_user_id' IS NULL OR pm.body ->> 'only_visible_to_user_id' = $2::text))) AND (m.body -> 'attachments') @> jsonb_build_array(jsonb_build_object('file_id', $1::text)))))) OR EXISTS (SELECT 1 FROM workspace_bots b JOIN memberships wm ON wm.workspace_id = b.workspace_id AND wm.user_id = $2 WHERE b.avatar_file_id = f.id AND b.workspace_id = f.workspace_id AND f.purpose = 'avatar' AND b.revoked_at IS NULL AND wm.deactivated_at IS NULL AND (wm.role <> 'guest' OR EXISTS (SELECT 1 FROM bot_channel_scopes bcs JOIN channel_members cm_g ON cm_g.channel_id = bcs.channel_id AND cm_g.user_id = $2 WHERE bcs.bot_id = b.id))) OR EXISTS (SELECT 1 FROM users u JOIN memberships wm ON wm.user_id = u.id AND wm.workspace_id = f.workspace_id WHERE u.avatar_file_id = f.id AND u.deactivated_at IS NULL AND wm.deactivated_at IS NULL AND (u.id = $2 OR EXISTS (SELECT 1 FROM memberships m_owner JOIN memberships m_viewer ON m_viewer.workspace_id = m_owner.workspace_id JOIN workspaces sw ON sw.id = m_owner.workspace_id WHERE m_owner.user_id = u.id AND m_owner.deactivated_at IS NULL AND m_viewer.user_id = $2 AND m_viewer.deactivated_at IS NULL AND sw.suspended_at IS NULL AND (m_viewer.role <> 'guest' OR EXISTS (SELECT 1 FROM channel_members cm_g JOIN channel_members cm_o ON cm_o.channel_id = cm_g.channel_id JOIN channels c_g ON c_g.id = cm_g.channel_id WHERE c_g.workspace_id = m_viewer.workspace_id AND cm_g.user_id = $2 AND cm_o.user_id = u.id))))))) AS allowed FROM files f JOIN workspaces fw ON fw.id = f.workspace_id WHERE f.id = $1", fid, uid)?.ok_or(ApiError::NotFound)?;
        err_if! { !row.get::<bool, _>("allowed") => ApiError::Forbidden; }
        let f = file_from_row(&row);
        f.uploaded_at.map(|_| f).ok_or(ApiError::NotFound)
    };
    pub async fn file_for_thumbnail_upload(p: &PgPool, fid: Uuid, uid: Uuid) -> ApiResult<StoredFile> => {
        let row = qo!(p, sqlx::AssertSqlSafe(format!("SELECT {FILE_COLS}, is_integration_upload FROM files WHERE id = $1")), fid)?.ok_or(ApiError::NotFound)?;
        let f = file_from_row(&row);
        let is_integration_upload: bool = row.get("is_integration_upload");
        err_if! { f.uploader_id != uid || is_integration_upload => ApiError::Forbidden; }
        ensure_workspace_member(p, f.workspace_id, uid).await?;
        let mut tx = p.begin().await?;
        crate::billing::ensure_workspace_writable_in_tx(&mut tx, f.workspace_id).await?;
        let _ = tx.rollback().await;
        err_if! {
            f.uploaded_at.is_none() => bad_err("file_not_uploaded", "文件尚未上传完成");
            !is_video_thumbnail_mime(&f.mime) => bad_err("thumbnail_upload_unsupported", "仅支持为视频文件上传封面缩略图");
        }
        Ok(f)
    };
    pub(crate) async fn validate_avatar_file_with_max_in_tx(tx: &mut PgTx<'_>, fid: Uuid, uid: Uuid, max_b: i64) -> ApiResult<StoredFile> => {
        let (ws, uploader, is_integration_upload): (Uuid, Uuid, bool) = sqlx::query_as("SELECT workspace_id, uploader_id, is_integration_upload FROM files WHERE id = $1").bind(fid).fetch_optional(&mut **tx).await?.ok_or(ApiError::NotFound)?;
        err_if! { uploader != uid || is_integration_upload => ApiError::Forbidden; }
        lock_workspace_memberships(tx, ws, &[uid]).await?;
        let row = qo!(&mut **tx, sqlx::AssertSqlSafe(format!("SELECT {FILE_COLS}, is_integration_upload FROM files WHERE id = $1 AND workspace_id = $2 FOR SHARE")), fid, ws)?.ok_or(ApiError::NotFound)?;
        let f = file_from_row(&row);
        let row_is_integration: bool = row.get("is_integration_upload");
        err_if! { f.uploader_id != uid || row_is_integration => ApiError::Forbidden; }
        validate_avatar_metadata_with_max(&f.mime, f.size, f.uploaded_at.is_some(), max_b)?;
        Ok(f)
    };
    #[allow(clippy::too_many_arguments)]
    pub async fn finish_upload_with_image_meta(p: &PgPool, fid: Uuid, uid: Uuid, lease: Uuid, sz: i64, cs: &str, meta: Option<&ImageMetadata>) -> ApiResult<()> => {
        finish_upload_with_image_meta_and_quota(p, fid, uid, lease, sz, cs, meta, None, MAX_FILE_SIZE, 100).await
    };
    #[allow(clippy::too_many_arguments)]
    pub async fn finish_upload_with_image_meta_and_quota(
        p: &PgPool,
        fid: Uuid,
        uid: Uuid,
        lease: Uuid,
        sz: i64,
        cs: &str,
        meta: Option<&ImageMetadata>,
        plans: Option<&PlansDomainConfig>,
        gmax: i64,
        pack_gb: i64,
    ) -> ApiResult<()> => {
        let mut tx = p.begin().await?;
        let Some(ws): Option<Uuid> = qso!(&mut *tx, "SELECT workspace_id FROM files WHERE id = $1 AND upload_lease = $2 AND uploaded_at IS NULL", fid, lease)? else { let _ = tx.rollback().await; return Err(lease_lost_err()); };
        lock_workspace_for_storage_quota_tx(&mut tx, ws).await?;
        lock_workspace_memberships(&mut tx, ws, &[uid]).await?;
        crate::billing::ensure_workspace_writable_in_tx(&mut tx, ws).await?;
        let Some(row) = qo!(
            &mut *tx,
            sqlx::AssertSqlSafe(format!(
                "SELECT {FILE_COLS}, (presign_expires_at > now() OR (upload_started_at IS NOT NULL AND upload_started_at > now() - interval '15 minutes')) AS currently_reserved FROM files WHERE id = $1 AND workspace_id = $2 AND upload_lease = $3 AND uploaded_at IS NULL FOR UPDATE"
            )),
            fid,
            ws,
            lease
        )? else {
            let _ = tx.rollback().await;
            return Err(lease_lost_err());
        };
        let f = file_from_row(&row);
        let currently_reserved: bool = row.get("currently_reserved");
        let delta_bytes = if !currently_reserved {
            sz
        } else if sz > f.size {
            sz.saturating_sub(f.size)
        } else {
            0
        };
        if delta_bytes > 0 {
            let loaded_plans;
            let effective_plans = match plans {
                Some(pl) => pl,
                None => {
                    let plans_val: Option<serde_json::Value> = qso!(&mut *tx, "SELECT config_public FROM platform_settings WHERE domain = 'plans'")?;
                    let billing_val: Option<serde_json::Value> = qso!(&mut *tx, "SELECT config_public FROM platform_settings WHERE domain = 'billing'")?;
                    let billing_enabled = billing_val
                        .as_ref()
                        .and_then(|v| v.get("enabled").and_then(serde_json::Value::as_bool))
                        .unwrap_or(false);
                    let mut cfg = plans_val
                        .as_ref()
                        .and_then(|v| PlansDomainConfig::from_json_with_env_overrides(v).ok())
                        .unwrap_or_else(PlansDomainConfig::default_with_env_overrides);
                    cfg.self_hosted_unrestricted = cfg.is_self_hosted_unrestricted(billing_enabled);
                    loaded_plans = cfg;
                    &loaded_plans
                }
            };
            if let Err(err) = check_storage_delta_within_quota_tx(&mut tx, ws, delta_bytes, effective_plans, gmax, pack_gb).await {
                del_and_enqueue_tx(&mut tx, &f).await?;
                tx.commit().await?;
                return Err(err);
            }
        }
        let (iw, ih, th) = meta.filter(|m| m.width > 0 && m.height > 0).map_or((None, None, None), |m| (Some(m.width), Some(m.height), m.thumbhash.as_deref().filter(|v| !v.is_empty())));
        if qb!(sqlx::query("UPDATE files SET size = $3, checksum = $4, uploaded_at = now(), upload_started_at = NULL, upload_lease = NULL, image_width = $5, image_height = $6, thumbhash = $7 WHERE id = $1 AND upload_lease = $2 AND uploaded_at IS NULL RETURNING 1"), fid, lease, sz, cs, iw, ih, th).fetch_optional(&mut *tx).await?.is_none() {
            let _ = tx.rollback().await;
            return Err(lease_lost_err());
        }
        tx.commit().await.map_err(Into::into)
    };
    pub async fn delete_file(p: &PgPool, fid: Uuid, uid: Uuid) -> ApiResult<StoredFile> => {
        let Some((ws_id, uploaded_at)): Option<(Uuid, Option<UtcDt>)> = sqlx::query_as("SELECT workspace_id, uploaded_at FROM files WHERE id = $1").bind(fid).fetch_optional(p).await? else {
            return Err(ApiError::NotFound);
        };
        if uploaded_at.is_none() {
            return Err(ApiError::NotFound);
        }
        let mut tx = p.begin().await?;
        lock_workspace_memberships(&mut tx, ws_id, &[uid]).await?;
        crate::billing::ensure_workspace_writable_in_tx(&mut tx, ws_id).await?;
        let row = qo!(&mut *tx, sqlx::AssertSqlSafe(format!("SELECT {FILE_COLS}, is_integration_upload FROM files WHERE id = $1 AND workspace_id = $2 FOR UPDATE")), fid, ws_id)?.ok_or(ApiError::NotFound)?;
        let f = file_from_row(&row);
        if f.uploaded_at.is_none() {
            return Err(ApiError::NotFound);
        }
        let is_integration_upload: bool = row.get("is_integration_upload");
        let role: String = qso!(&mut *tx, "SELECT role FROM memberships WHERE workspace_id = $1 AND user_id = $2 AND deactivated_at IS NULL", f.workspace_id, uid)?.ok_or(ApiError::Forbidden)?;
        let is_ws_manager = matches!(role.as_str(), "owner" | "admin");
        err_if! {
            (f.uploader_id != uid || is_integration_upload) && !is_ws_manager => ApiError::Forbidden;
            is_file_referenced(&mut tx, fid, f.workspace_id).await? => ApiError::conflict("file_referenced", "文件仍被消息或头像引用，无法删除");
        }
        del_and_enqueue_tx(&mut tx, &f).await?;
        tx.commit().await?;
        Ok(f)
    };
    pub(crate) async fn reclaim_unreferenced_attachment_files_in_tx(
        tx: &mut PgTx<'_>,
        workspace_id: Option<Uuid>,
        candidate_file_ids: &[Uuid],
    ) -> ApiResult<usize> => {
        if candidate_file_ids.is_empty() {
            return Ok(0);
        }
        let mut unique = candidate_file_ids.to_vec();
        unique.sort();
        unique.dedup();
        let rows = match workspace_id {
            Some(ws) => qa!(
                &mut **tx,
                sqlx::AssertSqlSafe(format!(
                    "SELECT {FILE_COLS} FROM files WHERE workspace_id = $1 AND id = ANY($2) AND purpose = 'attachment' ORDER BY id ASC FOR UPDATE SKIP LOCKED"
                )),
                ws,
                &unique
            )?,
            None => qa!(
                &mut **tx,
                sqlx::AssertSqlSafe(format!(
                    "SELECT {FILE_COLS} FROM files WHERE id = ANY($1) AND purpose = 'attachment' ORDER BY id ASC FOR UPDATE SKIP LOCKED"
                )),
                &unique
            )?,
        };
        let mut reclaimed = 0usize;
        for row in rows {
            let f = file_from_row(&row);
            if !is_file_referenced(tx, f.id, f.workspace_id).await? {
                del_and_enqueue_tx(tx, &f).await?;
                reclaimed += 1;
            }
        }
        Ok(reclaimed)
    };
    pub(crate) async fn reclaim_superseded_avatar_in_tx(tx: &mut PgTx<'_>, fid: Uuid, uid: Uuid) -> ApiResult<Option<StoredFile>> => {
        let Some(row) = qo!(&mut **tx, sqlx::AssertSqlSafe(format!("SELECT {FILE_COLS} FROM files WHERE id = $1 AND uploader_id = $2 AND purpose = 'avatar' FOR UPDATE SKIP LOCKED")), fid, uid)? else { return Ok(None); };
        let f = file_from_row(&row);
        if is_file_referenced(tx, fid, f.workspace_id).await? { return Ok(None); }
        del_and_enqueue_tx(tx, &f).await?;
        Ok(Some(f))
    };
    pub async fn cleanup_orphan_avatar_files(p: &PgPool, grace: StdDuration) -> Res<usize> => {
        let mut tx = p.begin().await?;
        let mut n = 0usize;
        for row in qa!(&mut *tx, "SELECT f.id, f.workspace_id, f.uploader_id, f.object_key, f.name, f.mime, f.size, f.checksum, f.uploaded_at, f.presign_expires_at, f.upload_started_at, f.upload_lease, f.storage_backend, f.storage_endpoint, f.storage_bucket FROM files f WHERE f.purpose = 'avatar' AND f.uploaded_at IS NOT NULL AND f.uploaded_at <= now() - ($1::bigint * interval '1 second') AND NOT EXISTS (SELECT 1 FROM users u WHERE u.avatar_file_id = f.id) AND NOT EXISTS (SELECT 1 FROM workspace_bots b WHERE b.avatar_file_id = f.id AND b.revoked_at IS NULL) AND NOT EXISTS (SELECT 1 FROM messages m JOIN channels c ON c.id = m.channel_id WHERE c.workspace_id = f.workspace_id AND m.deleted_at IS NULL AND (m.parent_id IS NULL OR EXISTS (SELECT 1 FROM messages pm WHERE pm.id = m.parent_id AND pm.deleted_at IS NULL)) AND (m.body -> 'attachments') @> jsonb_build_array(jsonb_build_object('file_id', f.id::text))) ORDER BY f.uploaded_at ASC LIMIT 64 FOR UPDATE OF f SKIP LOCKED", grace.as_secs().min(i64::MAX as u64) as i64)? {
            let f = file_from_row(&row);
            if !is_file_referenced(&mut tx, f.id, f.workspace_id).await? { del_and_enqueue_tx(&mut tx, &f).await?; n += 1; }
        }
        tx.commit().await?;
        Ok(n)
    };
    pub async fn flush_deleted_storage_objects(state: &AppState, batch: i64) -> Res<usize> => {
        let claimed = {
            let mut tx = state.db.begin().await?;
            let rows = qa!(
                &mut *tx,
                "WITH claimed AS (
                     SELECT id
                     FROM deleted_storage_objects d
                     WHERE d.completed_at IS NULL
                       AND d.not_before <= now()
                       AND NOT EXISTS (SELECT 1 FROM files f WHERE f.object_key = d.object_key)
                     ORDER BY d.attempts ASC, d.created_at ASC, d.id ASC
                     LIMIT $1
                     FOR UPDATE OF d SKIP LOCKED
                 )
                 UPDATE deleted_storage_objects d
                 SET not_before = now() + interval '5 minutes'
                 FROM claimed c
                 WHERE d.id = c.id
                 RETURNING d.id, d.object_key, d.storage_backend, d.storage_endpoint, d.storage_bucket",
                batch.clamp(1, 256)
            )?;
            tx.commit().await?;
            rows
        };
        let mut n = 0;
        for r in claimed {
            let (oid, key): (Uuid, String) = (r.get("id"), r.get("object_key"));
            let loc = loc_from_row(&r);
            let is_thumb_only = key.ends_with("-thumb");
            let base_key = key.strip_suffix("-thumb").unwrap_or(key.as_str());
            let still_live = is_object_key_referenced_in_files(&state.db, base_key, &loc).await?
                || (is_thumb_only && is_object_key_referenced_in_files(&state.db, &key, &loc).await?);
            if still_live {
                qx!(&state.db, "UPDATE deleted_storage_objects SET completed_at = now() WHERE id = $1", oid)?;
                n += 1;
                continue;
            }
            let Some(st) = state.try_storage_for_location(&loc) else {
                fail_deleted_obj(&state.db, oid, "storage_target_unavailable").await?;
                continue;
            };
            let res = if is_thumb_only {
                st.delete(&key).await
            } else {
                match st.delete(&key).await {
                    Ok(()) => st.delete(&thumbnail_object_key(&key)).await,
                    Err(e) => Err(e),
                }
            };
            match res {
                Ok(()) => {
                    qx!(&state.db, "UPDATE deleted_storage_objects SET completed_at = now() WHERE id = $1", oid)?;
                    n += 1;
                }
                Err(e) => fail_deleted_obj(&state.db, oid, &e.to_string()).await?,
            }
        }
        let _ = qx!(&state.db, "DELETE FROM deleted_storage_objects WHERE completed_at IS NOT NULL AND completed_at < now() - interval '7 days'");
        Ok(n)
    };
    async fn reconcile_row(p: &PgPool, st: &dyn Storage, r: &PgRow) -> Res<bool> => {
        use futures_util::StreamExt as _;
        let (fid, key, exp_sha): (Uuid, String, String) = (r.get(0), r.get(1), r.get(2));
        let Ok(present) = st.exists(&key).await else { return Ok(false); };
        if !present { qx!(p, "UPDATE files SET needs_upload_reconcile = false WHERE id = $1 AND needs_upload_reconcile = true AND upload_started_at IS NULL AND object_key = $2", fid, &key)?; return Ok(false); }
        let Ok(mut stream) = st.get_stream(&key).await else { return Ok(false); };
        let (mut hasher, mut total) = (Sha256::new(), 0i64);
        while let Some(chunk) = stream.next().await {
            let Ok(c) = chunk else { return Ok(false); };
            total = total.saturating_add(c.len() as i64);
            hasher.update(&c);
        }
        let actual = format!("{:x}", hasher.finalize());
        if actual != exp_sha { return Ok(false); }
        Ok(qo!(p, "UPDATE files SET size = $2, checksum = $3, uploaded_at = now(), upload_started_at = NULL, upload_lease = NULL, needs_upload_reconcile = false WHERE id = $1 AND uploaded_at IS NULL AND upload_started_at IS NULL AND needs_upload_reconcile = true AND object_key = $4 RETURNING 1", fid, total, actual, &key)?.is_some())
    };
    async fn cleanup_spool_inner(p: &PgPool, dir: &Path, bgt: Option<&SpoolBudget>, max_age: StdDuration, fresh: bool) -> Res<usize> => {
        let mut entries = match tokio::fs::read_dir(dir).await {
            Ok(e) => e,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => { if let Some(b) = bgt { b.reconcile_residual_files(HashMap::new()); } return Ok(0); }
            Err(e) => return Err(e.into()),
        };
        let (mut rm_cnt, mut surv, now) = (0, HashMap::new(), SystemTime::now());
        while let Some(ent) = entries.next_entry().await? {
            let path = ent.path();
            let Some(fnm) = path.file_name().and_then(|v| v.to_str()) else { continue; };
            if path.extension().and_then(|v| v.to_str()) != Some("tmp") || bgt.is_some_and(|b| b.is_live_path(&path)) { continue; }
            let meta = ent.metadata().await.ok();
            let age = meta.as_ref().and_then(|m| m.modified().ok()).and_then(|t| now.duration_since(t).ok()).unwrap_or_default();
            let sp = fnm.starts_with("upload-spool-");
            let nb_sp = fnm.starts_with("nb-blob-spool-");
            let rm = if sp {
                match parse_upload_spool_ids(fnm) {
                    Some((fid, l)) => !sqlx::query_scalar::<_, bool>("SELECT EXISTS(SELECT 1 FROM files WHERE id = $1 AND upload_lease = $2 AND uploaded_at IS NULL AND upload_started_at > now() - interval '5 minutes')").bind(fid).bind(l).fetch_one(p).await?,
                    None => true,
                }
            } else if nb_sp {
                match parse_nb_blob_spool_ids(fnm) {
                    Some((bid, l)) => !sqlx::query_scalar::<_, bool>("SELECT EXISTS(SELECT 1 FROM notebook_blobs WHERE id = $1 AND upload_lease = $2 AND uploaded_at IS NULL AND upload_started_at > now() - interval '5 minutes')").bind(bid).bind(l).fetch_one(p).await?,
                    None => true,
                }
            } else {
                meta.is_some() && age >= max_age
            };
            if rm {
                match tokio::fs::remove_file(&path).await {
                    Ok(()) => { rm_cnt += 1; if let Some(b) = bgt { b.release_residual_file(&path); } }
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => if let Some(b) = bgt { b.release_residual_file(&path); },
                    Err(_) => if let Some(m) = &meta { surv.insert(path, m.len()); },
                }
            } else if let Some((b, m)) = bgt.filter(|b| !b.is_live_path(&path)).zip(meta.as_ref()) && (sp || nb_sp || fresh || b.has_residual_file(&path) || age >= StdDuration::from_secs(30)) {
                surv.insert(path, m.len());
            }
        }
        if let Some(b) = bgt { b.reconcile_residual_files(surv); }
        Ok(rm_cnt)
    };
    pub async fn list_workspace_files_filtered(p: &PgPool, ws: Uuid, uid: Uuid, f: &WorkspaceFileFilter) -> ApiResult<Vec<FileDto>> => {
        ensure_workspace_member(p, ws, uid).await?;
        let pat = f.query.as_deref().map(str::trim).filter(|q| !q.is_empty()).map(|q| format!("%{}%", escape_like(q)));
        let sql = format!("SELECT f.id, f.name, f.mime, f.size, f.created_at, f.uploader_id, u.display_name AS uploader_name, u.avatar_file_id AS uploader_avatar_file_id, src.channel_id, src.channel_kind, src.channel_name, src.message_id, src.parent_id, f.image_width, f.image_height, f.thumbhash FROM files f JOIN users u ON u.id = f.uploader_id JOIN memberships wm ON wm.workspace_id = f.workspace_id AND wm.user_id = $2 LEFT JOIN LATERAL (SELECT c.id AS channel_id, c.kind AS channel_kind, {} AS channel_name, m.id AS message_id, m.parent_id AS parent_id FROM messages m JOIN channels c ON c.id = m.channel_id JOIN channel_members cm ON cm.channel_id = m.channel_id AND cm.user_id = $2 WHERE m.deleted_at IS NULL AND m.seq > cm.cleared_before_seq AND (wm.role <> 'guest' OR COALESCE((m.body ->> 'internal_only')::boolean, false) = false) AND (m.body ->> 'only_visible_to_user_id' IS NULL OR m.body ->> 'only_visible_to_user_id' = $2::text) AND (m.parent_id IS NULL OR EXISTS (SELECT 1 FROM messages pm WHERE pm.id = m.parent_id AND pm.deleted_at IS NULL AND pm.seq > cm.cleared_before_seq AND (wm.role <> 'guest' OR COALESCE((pm.body ->> 'internal_only')::boolean, false) = false) AND (pm.body ->> 'only_visible_to_user_id' IS NULL OR pm.body ->> 'only_visible_to_user_id' = $2::text))) AND c.workspace_id = f.workspace_id AND ($3::uuid IS NULL OR m.channel_id = $3) AND (m.body -> 'attachments') @> jsonb_build_array(jsonb_build_object('file_id', f.id::text)) ORDER BY m.created_at DESC LIMIT 1) src ON true WHERE f.workspace_id = $1 AND wm.deactivated_at IS NULL AND f.uploaded_at IS NOT NULL AND (src.channel_id IS NOT NULL OR (f.uploader_id = $2 AND NOT f.is_integration_upload AND f.purpose <> 'avatar' AND NOT EXISTS (SELECT 1 FROM users av WHERE av.avatar_file_id = f.id) AND NOT EXISTS (SELECT 1 FROM messages m_any JOIN channels c_any ON c_any.id = m_any.channel_id WHERE c_any.workspace_id = f.workspace_id AND m_any.deleted_at IS NULL AND (m_any.parent_id IS NULL OR EXISTS (SELECT 1 FROM messages pm_any WHERE pm_any.id = m_any.parent_id AND pm_any.deleted_at IS NULL)) AND (m_any.body -> 'attachments') @> jsonb_build_array(jsonb_build_object('file_id', f.id::text))))) AND ($3::uuid IS NULL OR src.channel_id = $3) AND ($4::uuid IS NULL OR f.uploader_id = $4) AND ($5::text IS NULL OR f.name ILIKE $5 ESCAPE '\\') AND ($8::timestamptz IS NULL OR $9::uuid IS NULL OR (f.created_at, f.id) < ($8::timestamptz, $9::uuid)) ORDER BY f.created_at DESC, f.id DESC LIMIT $6 OFFSET $7", channel_display_name_sql("c", "$2"));
        Ok(qb!(sqlx::query(sqlx::AssertSqlSafe(sql)), ws, uid, f.channel_id, f.uploader_id, pat, f.limit.unwrap_or(200).clamp(1, 500), f.offset.unwrap_or(0).max(0), f.cursor_created_at, f.cursor_id).fetch_all(p).await?.into_iter().map(|r| {
            let (width, height) = r.get::<Option<i32>, _>(13).zip(r.get::<Option<i32>, _>(14)).filter(|&(w, h)| w > 0 && h > 0).map_or((None, None), |(w, h)| (Some(w), Some(h)));
            let thumbhash = r.get::<Option<String>, _>(15).filter(|v| !v.is_empty());
            from_row!(r => FileDto { id: 0, name: 1, mime: 2, size: 3, created_at: 4, uploader_id: 5, uploader_name: 6, uploader_avatar_file_id: 7, channel_id: 8, channel_kind: 9, channel_name: 10, message_id: 11, parent_id: 12; width = width, height = height, thumbhash = thumbhash })
        }).collect())
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_files_over_100mb() {
        let result = validate_file_metadata("huge.png", "image/png", MAX_FILE_SIZE + 1);
        assert!(matches!(result, Err(ApiError::PayloadTooLarge)));
    }

    #[test]
    fn media_thumbnail_family_isolates_raster_video_and_other_mimes() {
        assert_eq!(media_thumbnail_family("image/png"), Some("raster"));
        assert_eq!(media_thumbnail_family("image/jpeg"), Some("raster"));
        assert_eq!(media_thumbnail_family("video/mp4"), Some("video"));
        assert_eq!(media_thumbnail_family("video/quicktime"), Some("video"));
        assert_ne!(
            media_thumbnail_family("image/png"),
            media_thumbnail_family("video/mp4")
        );
        assert_eq!(media_thumbnail_family("application/pdf"), None);
        assert_eq!(media_thumbnail_family("image/svg+xml"), None);
    }

    #[test]
    fn accepts_mattermost_file_types_and_rejects_malformed_metadata() {
        for (name, mime) in [
            ("archive.zip", "application/zip"),
            ("demo.mp4", "video/mp4"),
            ("voice.mp3", "audio/mpeg"),
            ("vector.svg", "image/svg+xml"),
            ("config.json", "application/json"),
            ("design.fig", "application/octet-stream"),
            ("notes.md", "text/markdown"),
            ("report.pdf", "application/pdf"),
        ] {
            assert!(
                validate_file_metadata(name, mime, 1024).is_ok(),
                "expected {name} ({mime}) to be accepted"
            );
        }

        assert!(matches!(
            validate_file_metadata("bad.bin", "not-a-mime", 12),
            Err(ApiError::BadRequest {
                code: "file_type_unsupported",
                ..
            })
        ));
        assert!(matches!(
            validate_file_metadata("bad.bin", "text/plain\r\nX-Injected: 1", 12),
            Err(ApiError::BadRequest {
                code: "file_type_unsupported",
                ..
            })
        ));
        assert!(matches!(
            validate_file_metadata("../secret.txt", "text/plain", 12),
            Err(ApiError::BadRequest {
                code: "file_name_length",
                ..
            })
        ));
    }

    #[test]
    fn normalizes_parameterized_and_generic_mimes_and_extension_policy() {
        assert_eq!(
            normalize_mime("text/plain; charset=utf-8", "notes.txt").unwrap(),
            "text/plain"
        );
        assert_eq!(
            normalize_mime("", "slides.pptx").unwrap(),
            "application/vnd.openxmlformats-officedocument.presentationml.presentation"
        );
        assert_eq!(
            normalize_mime("application/octet-stream", "archive.7z").unwrap(),
            "application/x-7z-compressed"
        );
        assert_eq!(
            normalize_mime("application/octet-stream", "custom.unknownext").unwrap(),
            "application/octet-stream"
        );
        // Binary octet-stream from S3/COS/older browsers infers from filename; video formats & TypeScript stay distinct.
        assert_eq!(
            normalize_mime("binary/octet-stream", "clip.mp4").unwrap(),
            "video/mp4"
        );
        assert_eq!(
            normalize_mime("binary/octet-stream", "recording.mov").unwrap(),
            "video/quicktime"
        );
        assert_eq!(
            normalize_mime("binary/octet-stream", "capture.3g2").unwrap(),
            "video/3gpp2"
        );
        assert_eq!(
            normalize_mime("binary/octet-stream", "camcorder.mts").unwrap(),
            "video/mp2t"
        );
        assert_eq!(
            normalize_mime("binary/octet-stream", "bluray.m2ts").unwrap(),
            "video/mp2t"
        );
        assert_eq!(
            normalize_mime("binary/octet-stream", "clip.ogv").unwrap(),
            "video/ogg"
        );
        assert_eq!(
            normalize_mime("application/octet-stream", "app.ts").unwrap(),
            "text/typescript"
        );
        // Security (S5C-1): Active web content types (including `+xml` disguised under safe
        // extensions like `diagram.png` or `clip.mp4`) MUST be coerced to `application/octet-stream`.
        for (raw, fname) in [
            ("image/xhtml+xml", "diagram.png"),
            ("video/foo+xml", "clip.mp4"),
            ("image/svg+xml", "vector.svg"),
            ("text/html; charset=utf-8", "report.png"),
            ("application/xml", "feed.png"),
            ("", "phish.html"),
            ("application/octet-stream", "payload.xhtml"),
            ("text/javascript", "app.png"),
        ] {
            assert_eq!(
                normalize_mime(raw, fname).unwrap(),
                "application/octet-stream",
                "active web content ({raw}, {fname}) must normalize to application/octet-stream"
            );
        }
        // Extension blocking normalizes optional leading dot and does not false-positive on suffix substrings.
        let blocked = vec!["exe".to_string(), ".bat".to_string()];
        assert!(
            validate_file_with_policy(
                "tool.exe",
                "application/octet-stream",
                10,
                MAX_FILE_SIZE,
                &blocked
            )
            .is_err()
        );
        assert!(
            validate_file_with_policy("indexe", "text/plain", 10, MAX_FILE_SIZE, &blocked).is_ok()
        );
    }

    #[test]
    fn checksum_is_sha256_hex() {
        let checksum = checksum_hex(b"hello");
        assert_eq!(
            checksum,
            "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824"
        );
        assert!(normalize_checksum(Some(&checksum)).is_ok());
        assert!(normalize_checksum(Some("not-a-checksum")).is_err());
    }

    #[test]
    fn generates_webp_thumbnail_downscaled_to_retina_960px_with_tall_screenshot_floor() {
        let mut img = image::RgbaImage::new(1600, 1200);
        for pixel in img.pixels_mut() {
            *pixel = image::Rgba([37, 99, 235, 255]);
        }
        let mut png_bytes = std::io::Cursor::new(Vec::new());
        image::DynamicImage::ImageRgba8(img)
            .write_to(&mut png_bytes, image::ImageFormat::Png)
            .unwrap();
        let (thumb, mime) = generate_raster_thumbnail(png_bytes.get_ref()).expect("thumbnail");
        assert_eq!(mime, "image/webp");
        let decoded = image::load_from_memory(&thumb).unwrap();
        assert_eq!(decoded.width(), DEFAULT_THUMBNAIL_MAX_DIM);
        assert_eq!(decoded.height(), 720);

        // Tall iPhone screenshot (1290x2796): preserves 480px short-side floor so text stays sharp.
        assert_eq!(
            compute_thumbnail_dims(1290, 2796, DEFAULT_THUMBNAIL_MAX_DIM),
            (480, 1040)
        );
        // Extreme 1:4 long screenshot (1200x4800): keeps 480px width and caps height at 1920px.
        assert_eq!(
            compute_thumbnail_dims(1200, 4800, DEFAULT_THUMBNAIL_MAX_DIM),
            (480, 1920)
        );
        // Small explicit bound (< 560) strictly obeys box cap.
        assert_eq!(compute_thumbnail_dims(1200, 800, 200), (200, 133));
    }

    #[test]
    fn generates_webp_thumbnail_honoring_exif_orientation() {
        // Landscape 80x40 image (top half red, bottom half blue) tagged with
        // EXIF Orientation = 6 (rotate 90 degrees CW -> portrait 40x80 with
        // red on the right side).
        let mut img = image::RgbImage::new(80, 40);
        for (x, y, pixel) in img.enumerate_pixels_mut() {
            *pixel = if y < 20 {
                image::Rgb([220, 20, 20])
            } else {
                image::Rgb([20, 20, 220])
            };
            let _ = x;
        }
        let mut jpeg_buf = Vec::new();
        image::DynamicImage::ImageRgb8(img)
            .write_to(
                &mut std::io::Cursor::new(&mut jpeg_buf),
                image::ImageFormat::Jpeg,
            )
            .unwrap();
        assert_eq!(&jpeg_buf[0..2], &[0xFF, 0xD8]);

        // Build minimal big-endian EXIF APP1 segment with Orientation=6 (0x0112).
        let exif_payload: &[u8] = &[
            b'E', b'x', b'i', b'f', 0x00, 0x00, // Exif header
            b'M', b'M', 0x00, 0x2A, // Big-endian TIFF magic
            0x00, 0x00, 0x00, 0x08, // Offset to 0th IFD
            0x00, 0x01, // 1 IFD entry
            0x01, 0x12, // Tag: Orientation
            0x00, 0x03, // Type: SHORT
            0x00, 0x00, 0x00, 0x01, // Count: 1
            0x00, 0x06, 0x00, 0x00, // Value: 6 (90 CW)
            0x00, 0x00, 0x00, 0x00, // Next IFD offset: 0
        ];
        let seg_len = (exif_payload.len() + 2) as u16;
        let mut exif_jpeg = Vec::with_capacity(jpeg_buf.len() + exif_payload.len() + 4);
        exif_jpeg.extend_from_slice(&jpeg_buf[0..2]); // SOI
        exif_jpeg.extend_from_slice(&[0xFF, 0xE1]); // APP1 marker
        exif_jpeg.extend_from_slice(&seg_len.to_be_bytes());
        exif_jpeg.extend_from_slice(exif_payload);
        exif_jpeg.extend_from_slice(&jpeg_buf[2..]);

        let (thumb, mime) = generate_bounded_webp_thumbnail(&exif_jpeg, 200).expect("thumbnail");
        assert_eq!(mime, "image/webp");
        let decoded = image::load_from_memory(&thumb).unwrap().to_rgb8();
        assert_eq!(decoded.width(), 40);
        assert_eq!(decoded.height(), 80);
        // After 90 deg CW rotation, former top-half red pixels land on the right (x=30)
        // and former bottom-half blue pixels land on the left (x=10).
        let right_px = decoded.get_pixel(30, 40);
        let left_px = decoded.get_pixel(10, 40);
        assert!(
            right_px[0] > 150 && right_px[2] < 80,
            "expected red on right, got {right_px:?}"
        );
        assert!(
            left_px[2] > 150 && left_px[0] < 80,
            "expected blue on left, got {left_px:?}"
        );

        let analysis = analyze_raster_image_and_thumbnail(&exif_jpeg, 200).expect("analysis");
        assert_eq!(analysis.width, 40);
        assert_eq!(analysis.height, 80);
        assert_eq!(analysis.thumbnail_mime, "image/webp");
        let hash_b64 = analysis.thumbhash.as_deref().expect("thumbhash");
        assert!(hash_b64.len() >= 20, "unexpected short hash: {hash_b64}");
        let raw_hash = base64::Engine::decode(&base64::engine::general_purpose::STANDARD, hash_b64)
            .expect("valid base64");
        let (dw, dh, _) = crate::thumbhash::thumb_hash_to_rgba(&raw_hash).expect("decode hash");
        assert!(dh > dw, "thumbhash preserved portrait EXIF: {dw}x{dh}");

        // Header-only probe honors EXIF Orientation=6 without decoding pixels.
        let probed = probe_raster_image_dimensions(&exif_jpeg).expect("header probe");
        assert_eq!(probed.width, 40);
        assert_eq!(probed.height, 80);
        assert!(probed.thumbhash.is_none());

        // Fast metadata path extracts EXIF dimensions + ThumbHash without WebP encode.
        let fast = analyze_raster_image_metadata_fast(&exif_jpeg).expect("fast metadata");
        assert_eq!(fast.width, 40);
        assert_eq!(fast.height, 80);
        assert_eq!(fast.thumbhash.as_deref(), Some(hash_b64));

        // Client dimension sanitizer accepts valid bounds and rejects invalid/huge values.
        assert_eq!(
            sanitize_client_image_dimensions(Some(1920), Some(1080)),
            Some(ImageMetadata {
                width: 1920,
                height: 1080,
                thumbhash: None,
            })
        );
        assert!(sanitize_client_image_dimensions(Some(0), Some(100)).is_none());
        assert!(sanitize_client_image_dimensions(Some(12_001), Some(100)).is_none());
        assert!(sanitize_client_image_dimensions(Some(10_000), Some(10_000)).is_none());
    }

    #[test]
    fn direct_upload_window_scales_with_size_and_respects_cap() {
        // Small files keep the configured presign TTL unchanged.
        assert_eq!(direct_upload_window_secs(10 * 1024, 900), 900);
        // 100 MiB adds 800s transfer buffer at 128 KiB/s on top of 15m TTL.
        assert_eq!(direct_upload_window_secs(100 * 1024 * 1024, 900), 1_700);
        // 512 MiB adds 4096s (~68.3m) so slow uploads do not expire before /complete.
        assert_eq!(direct_upload_window_secs(512 * 1024 * 1024, 900), 4_996);
        // Extreme sizes cap at MAX_DIRECT_UPLOAD_WINDOW_SECS (6 hours).
        assert_eq!(
            direct_upload_window_secs(5 * 1024 * 1024 * 1024, 900),
            MAX_DIRECT_UPLOAD_WINDOW_SECS
        );
        // Floor clamp protects against zero/negative base TTL.
        assert_eq!(direct_upload_window_secs(0, 0), 60);
    }

    #[test]
    fn video_thumbnail_mime_predicate_matches_video_only() {
        assert!(is_video_thumbnail_mime("video/mp4"));
        assert!(is_video_thumbnail_mime("VIDEO/QUICKTIME; codecs=avc1"));
        assert!(is_video_thumbnail_mime("video/webm"));
        assert!(!is_video_thumbnail_mime("image/png"));
        assert!(!is_video_thumbnail_mime("audio/mpeg"));
        assert!(!is_video_thumbnail_mime("application/pdf"));
        assert!(!is_video_thumbnail_mime(""));
    }

    #[test]
    fn webp_forged_4gib_exif_chunk_fails_closed_without_oom() {
        // Construct a ~52-byte 1x1 VP8X WebP with EXIF flag (0x08) and an EXIF chunk
        // declaring 0xFFFF_FFFF (~4 GiB) bytes. Without container validation this caused
        // `image-webp` (`memory_limit = usize::MAX`) to OOM inside `dec.orientation()` (C-1-p001).
        let mut forged = Vec::with_capacity(56);
        forged.extend_from_slice(b"RIFF");
        forged.extend_from_slice(&44u32.to_le_bytes()); // RIFF size
        forged.extend_from_slice(b"WEBP");
        // VP8X chunk (10 bytes): EXIF flag = 0x08, canvas 1x1 (0, 0)
        forged.extend_from_slice(b"VP8X");
        forged.extend_from_slice(&10u32.to_le_bytes());
        forged.extend_from_slice(&[0x08, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        // Minimal 1x1 VP8L chunk (14 bytes)
        forged.extend_from_slice(b"VP8L");
        forged.extend_from_slice(&6u32.to_le_bytes());
        forged.extend_from_slice(&[0x2f, 0x00, 0x00, 0x00, 0x00, 0x00]);
        // Forged EXIF chunk declaring 0xFFFF_FFFF (~4 GiB) payload
        forged.extend_from_slice(b"EXIF");
        forged.extend_from_slice(&0xFFFF_FFFFu32.to_le_bytes());
        forged.extend_from_slice(&[0u8; 4]);

        assert!(probe_raster_image_dimensions(&forged).is_none());
        assert!(analyze_raster_image_metadata_fast(&forged).is_none());
        assert!(generate_raster_thumbnail(&forged).is_none());
        assert!(analyze_raster_image_and_thumbnail(&forged, 200).is_none());
    }

    #[test]
    fn valid_vp8x_webp_with_exif_orientation_rotates_safely() {
        // Encode a valid 80x40 WebP, then wrap its VP8L/VP8 chunk in a valid VP8X + EXIF
        // container with Orientation=6 (Rotate 90 CW -> 40x80).
        let mut img = image::RgbaImage::new(80, 40);
        for pixel in img.pixels_mut() {
            *pixel = image::Rgba([20, 120, 220, 255]);
        }
        let mut raw_webp = std::io::Cursor::new(Vec::new());
        image::DynamicImage::ImageRgba8(img)
            .write_to(&mut raw_webp, image::ImageFormat::WebP)
            .unwrap();
        let raw_webp = raw_webp.into_inner();
        assert_eq!(&raw_webp[0..4], b"RIFF");
        assert_eq!(&raw_webp[8..12], b"WEBP");
        let payload_chunk = &raw_webp[12..]; // VP8L or VP8 chunk (already padded)

        // Minimal big-endian TIFF EXIF with Orientation=6 (90 CW)
        let exif_chunk: &[u8] = &[
            b'M', b'M', 0x00, 0x2A, 0x00, 0x00, 0x00, 0x08, 0x00, 0x01, 0x01, 0x12, 0x00, 0x03,
            0x00, 0x00, 0x00, 0x01, 0x00, 0x06, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
        ];
        let mut body = Vec::new();
        body.extend_from_slice(b"WEBP");
        body.extend_from_slice(b"VP8X");
        body.extend_from_slice(&10u32.to_le_bytes());
        // Flags: EXIF (0x08) | ALPHA (0x10)
        body.extend_from_slice(&[0x18, 0, 0, 0]);
        // Canvas width - 1 = 79 (LE24), height - 1 = 39 (LE24)
        body.extend_from_slice(&[79, 0, 0, 39, 0, 0]);
        body.extend_from_slice(payload_chunk);
        if body.len() % 2 == 1 {
            body.push(0);
        }
        body.extend_from_slice(b"EXIF");
        body.extend_from_slice(&(exif_chunk.len() as u32).to_le_bytes());
        body.extend_from_slice(exif_chunk);
        if body.len() % 2 == 1 {
            body.push(0);
        }

        let mut vp8x_webp = Vec::with_capacity(8 + body.len());
        vp8x_webp.extend_from_slice(b"RIFF");
        vp8x_webp.extend_from_slice(&(body.len() as u32).to_le_bytes());
        vp8x_webp.extend_from_slice(&body);

        let probed = probe_raster_image_dimensions(&vp8x_webp).expect("probe valid VP8X EXIF");
        assert_eq!((probed.width, probed.height), (40, 80));

        let analysis =
            analyze_raster_image_and_thumbnail(&vp8x_webp, 200).expect("decode valid VP8X EXIF");
        assert_eq!((analysis.width, analysis.height), (40, 80));
    }

    #[test]
    fn webp_vp8x_1x1_with_inner_16383x16383_vp8_frame_rejected_without_alloc() {
        // ~48-byte crafted VP8X(1x1) + VP8(16383x16383) payload that previously bypassed
        // VP8X canvas dimension checks and caused `image-webp` Vp8Decoder to allocate ~384 MiB (C-1-p001).
        let mut body = Vec::new();
        body.extend_from_slice(b"WEBP");
        // VP8X (10 bytes): canvas 1x1
        body.extend_from_slice(b"VP8X");
        body.extend_from_slice(&10u32.to_le_bytes());
        body.extend_from_slice(&[0u8; 10]);
        // Inner VP8 lossy keyframe declaring 16383x16383
        let mut vp8_frame = [0u8; 10];
        vp8_frame[0] = 0x10; // keyframe bit 0 == 0
        vp8_frame[3..6].copy_from_slice(&[0x9d, 0x01, 0x2a]);
        vp8_frame[6..8].copy_from_slice(&16383u16.to_le_bytes());
        vp8_frame[8..10].copy_from_slice(&16383u16.to_le_bytes());
        body.extend_from_slice(b"VP8 ");
        body.extend_from_slice(&(vp8_frame.len() as u32).to_le_bytes());
        body.extend_from_slice(&vp8_frame);

        let mut webp = Vec::with_capacity(8 + body.len());
        webp.extend_from_slice(b"RIFF");
        webp.extend_from_slice(&(body.len() as u32).to_le_bytes());
        webp.extend_from_slice(&body);
        assert_eq!(webp.len(), 48);

        assert!(probe_raster_image_dimensions(&webp).is_none());
        assert!(analyze_raster_image_metadata_fast(&webp).is_none());
        assert!(generate_raster_thumbnail(&webp).is_none());
        assert!(analyze_raster_image_and_thumbnail(&webp, 200).is_none());
    }

    #[test]
    fn webp_vp8l_meta_huffman_65536_groups_bomb_rejected_without_alloc() {
        // Construct a tiny 1x1 VP8L bitstream whose meta-Huffman entropy image contains a single
        // pixel (R=255, G=255) -> `num_huff_groups = 65536`. Without bounded VP8L pre-parsing,
        // `image-webp` attempts to allocate ~660 MiB of Huffman tables (C-1-p001).
        struct BitWriter {
            bytes: Vec<u8>,
            cur: u64,
            nbits: u8,
        }
        impl BitWriter {
            fn push(&mut self, val: u32, n: u8) {
                self.cur |= u64::from(val) << self.nbits;
                self.nbits += n;
                while self.nbits >= 8 {
                    self.bytes.push((self.cur & 0xff) as u8);
                    self.cur >>= 8;
                    self.nbits -= 8;
                }
            }
            fn finish(mut self) -> Vec<u8> {
                if self.nbits > 0 {
                    self.bytes.push((self.cur & 0xff) as u8);
                }
                self.bytes
            }
        }

        let mut bw = BitWriter {
            bytes: Vec::new(),
            cur: 0,
            nbits: 0,
        };
        // VP8L header: signature 0x2f, width=1 (0), height=1 (0), alpha=0, version=0
        bw.push(0x2f, 8);
        bw.push(0, 14);
        bw.push(0, 14);
        bw.push(0, 1);
        bw.push(0, 3);
        // No transforms (0), main image no color cache (0), use_meta_huffman = 1, huffman_bits = 2 (0)
        bw.push(0, 1);
        bw.push(0, 1);
        bw.push(1, 1);
        bw.push(0, 3);
        // Entropy image (1x1): no color cache (0), then 5 single-symbol simple Huffman trees:
        // GREEN=255, RED=255, BLUE=0, ALPHA=0, DIST=0
        bw.push(0, 1);
        for sym in [255u32, 255, 0, 0, 0] {
            bw.push(1, 1); // simple = 1
            bw.push(0, 1); // num_symbols = 1
            if sym > 1 {
                bw.push(1, 1); // is_first_8bits = 1
                bw.push(sym, 8);
            } else {
                bw.push(0, 1); // is_first_8bits = 0
                bw.push(sym, 1);
            }
        }
        // Single-node entropy pixel consumes 0 bits! Now pad a few dummy bytes.
        bw.push(0, 16);
        let vp8l = bw.finish();

        let mut body = Vec::new();
        body.extend_from_slice(b"WEBP");
        body.extend_from_slice(b"VP8L");
        body.extend_from_slice(&(vp8l.len() as u32).to_le_bytes());
        body.extend_from_slice(&vp8l);
        if body.len() % 2 == 1 {
            body.push(0);
        }
        let mut webp = Vec::with_capacity(8 + body.len());
        webp.extend_from_slice(b"RIFF");
        webp.extend_from_slice(&(body.len() as u32).to_le_bytes());
        webp.extend_from_slice(&body);

        assert!(validate_vp8l_bitstream_bounded(&vp8l, 1, 1, false).is_none());
        assert!(analyze_raster_image_metadata_fast(&webp).is_none());
        assert!(generate_raster_thumbnail(&webp).is_none());
        assert!(analyze_raster_image_and_thumbnail(&webp, 200).is_none());
    }

    #[test]
    fn webp_anmf_mismatched_inner_vp8_dimensions_rejected() {
        // Animated VP8X(16x16) + ANIM + ANMF(16x16) containing inner VP8(16383x16383)
        let mut vp8_frame = [0u8; 10];
        vp8_frame[0] = 0x10;
        vp8_frame[3..6].copy_from_slice(&[0x9d, 0x01, 0x2a]);
        vp8_frame[6..8].copy_from_slice(&16383u16.to_le_bytes());
        vp8_frame[8..10].copy_from_slice(&16383u16.to_le_bytes());

        let mut anmf = Vec::new();
        // fx=0, fy=0, fw-1=15, fh-1=15, duration=0, flags=0
        anmf.extend_from_slice(&[0, 0, 0, 0, 0, 0, 15, 0, 0, 15, 0, 0, 0, 0, 0, 0]);
        anmf.extend_from_slice(b"VP8 ");
        anmf.extend_from_slice(&(vp8_frame.len() as u32).to_le_bytes());
        anmf.extend_from_slice(&vp8_frame);

        let mut body = Vec::new();
        body.extend_from_slice(b"WEBP");
        body.extend_from_slice(b"VP8X");
        body.extend_from_slice(&10u32.to_le_bytes());
        body.extend_from_slice(&[0x02, 0, 0, 0, 15, 0, 0, 15, 0, 0]);
        body.extend_from_slice(b"ANIM");
        body.extend_from_slice(&6u32.to_le_bytes());
        body.extend_from_slice(&[0u8; 6]);
        body.extend_from_slice(b"ANMF");
        body.extend_from_slice(&(anmf.len() as u32).to_le_bytes());
        body.extend_from_slice(&anmf);

        let mut webp = Vec::with_capacity(8 + body.len());
        webp.extend_from_slice(b"RIFF");
        webp.extend_from_slice(&(body.len() as u32).to_le_bytes());
        webp.extend_from_slice(&body);

        assert!(probe_raster_image_dimensions(&webp).is_none());
        assert!(analyze_raster_image_and_thumbnail(&webp, 200).is_none());
    }

    #[test]
    fn webp_anmf_alph_plus_junk_disguised_vp8_16383x16383_rejected_c1_p001() {
        // 96-byte crafted ANMF(ALPH + JUNK[16383x16383 VP8]) that previously bypassed
        // FourCC-filtered sub-chunk checks because `image-webp` feeds ANY chunk after `ALPH`
        // straight into `Vp8Decoder::decode_frame` without checking its FourCC (C-1-p001).
        let mut vp8_frame = [0u8; 10];
        vp8_frame[0] = 0x10; // keyframe
        vp8_frame[3..6].copy_from_slice(&[0x9d, 0x01, 0x2a]);
        vp8_frame[6..8].copy_from_slice(&16383u16.to_le_bytes());
        vp8_frame[8..10].copy_from_slice(&16383u16.to_le_bytes());

        let mut anmf = Vec::new();
        // fx=0, fy=0, fw=1, fh=1, duration=0, flags=0
        anmf.extend_from_slice(&[0u8; 16]);
        // 1x1 uncompressed ALPH (2 bytes: header=0x00, alpha=0xff)
        anmf.extend_from_slice(b"ALPH");
        anmf.extend_from_slice(&2u32.to_le_bytes());
        anmf.extend_from_slice(&[0x00, 0xff]);
        // Disguised `JUNK` FourCC containing a 16383x16383 VP8 keyframe
        anmf.extend_from_slice(b"JUNK");
        anmf.extend_from_slice(&(vp8_frame.len() as u32).to_le_bytes());
        anmf.extend_from_slice(&vp8_frame);

        let mut body = Vec::new();
        body.extend_from_slice(b"WEBP");
        body.extend_from_slice(b"VP8X");
        body.extend_from_slice(&10u32.to_le_bytes());
        body.extend_from_slice(&[0x12, 0, 0, 0, 0, 0, 0, 0, 0, 0]); // ANIM | ALPHA, 1x1
        body.extend_from_slice(b"ANIM");
        body.extend_from_slice(&6u32.to_le_bytes());
        body.extend_from_slice(&[0u8; 6]);
        body.extend_from_slice(b"ANMF");
        body.extend_from_slice(&(anmf.len() as u32).to_le_bytes());
        body.extend_from_slice(&anmf);

        let mut webp = Vec::with_capacity(8 + body.len());
        webp.extend_from_slice(b"RIFF");
        webp.extend_from_slice(&(body.len() as u32).to_le_bytes());
        webp.extend_from_slice(&body);
        assert!(webp.len() <= 104);

        assert!(probe_raster_image_dimensions(&webp).is_none());
        assert!(analyze_raster_image_metadata_fast(&webp).is_none());
        assert!(analyze_raster_image_and_thumbnail(&webp, 200).is_none());
    }

    #[test]
    fn webp_vp8_partition_size_bomb_and_oversized_16bit_png_rejected() {
        // 1. VP8 frame declaring first_partition_size = 500 KiB inside a 16-byte chunk -> rejected.
        let mut vp8_bad_p0 = [0u8; 16];
        let tag = (500_000u32 << 5) & 0x00ff_ffff;
        vp8_bad_p0[0] = (tag & 0xff) as u8;
        vp8_bad_p0[1] = ((tag >> 8) & 0xff) as u8;
        vp8_bad_p0[2] = ((tag >> 16) & 0xff) as u8;
        vp8_bad_p0[3..6].copy_from_slice(&[0x9d, 0x01, 0x2a]);
        vp8_bad_p0[6..8].copy_from_slice(&1u16.to_le_bytes());
        vp8_bad_p0[8..10].copy_from_slice(&1u16.to_le_bytes());
        assert!(!validate_vp8_frame_header(&vp8_bad_p0, 1, 1, true));

        // 2. VP8 frame with valid small first_partition_size (6 bytes, log2_num_partitions=3 -> 8 partitions)
        //    and forged 24-bit multi-partition sizes of 0xFFFFFF (16 MiB each) -> rejected!
        //    Bits in first partition: color_space=0, pixel_type=0, segments=0, filter_type=0,
        //    filter_level=0(6), sharpness=0(3), lf_adj=0, log2_parts=3(11) -> 14 zero bits then 2 one bits.
        //    With arithmetic coding at prob=128, exact bytes for 14 zeros + 2 ones: 0x00, 0x03, 0x00, 0x00.
        let mut vp8_multi_bomb = Vec::new();
        let tag2 = (4u32 << 5) & 0x00ff_ffff; // first_partition_size = 4
        vp8_multi_bomb.push((tag2 & 0xff) as u8);
        vp8_multi_bomb.push(((tag2 >> 8) & 0xff) as u8);
        vp8_multi_bomb.push(((tag2 >> 16) & 0xff) as u8);
        vp8_multi_bomb.extend_from_slice(&[0x9d, 0x01, 0x2a]);
        vp8_multi_bomb.extend_from_slice(&1u16.to_le_bytes());
        vp8_multi_bomb.extend_from_slice(&1u16.to_le_bytes());
        // First partition (4 bytes) decoding 14 zero bits + 2 one bits (`num_partitions = 8`)
        vp8_multi_bomb.extend_from_slice(&[0x00, 0x03, 0xFF, 0xFF]);
        // 7 forged 24-bit partition sizes (0xFF_FFFF = 16 MiB each = 112 MiB total)
        vp8_multi_bomb.extend_from_slice(&[0xFF; 21]);
        assert!(!validate_vp8_frame_header(&vp8_multi_bomb, 1, 1, true));

        // 3. X-146712434f: An 8000x8000 16-bit grayscale PNG (decoded 128 MiB > 64 MiB cap
        //    and 64 MP > 36 MP pixel cap) must be rejected before decode, while a standard 12 MP
        //    (4032x3024) Rgb8 smartphone JPEG WITH EXIF Rotate90 MUST still decode and thumbnail!
        let img16 = image::ImageBuffer::<image::Luma<u16>, Vec<u16>>::from_pixel(
            8000,
            5000,
            image::Luma([32768u16]),
        );
        let mut png_bytes = std::io::Cursor::new(Vec::new());
        image::DynamicImage::ImageLuma16(img16)
            .write_to(&mut png_bytes, image::ImageFormat::Png)
            .unwrap();
        assert!(decode_oriented_raster_guarded(png_bytes.get_ref()).is_none());

        // 12.19 MP (4032x3024) Rgb8 JPEG with EXIF Orientation=6 (Rotate90 CW -> 3024x4032)
        let phone_rgb = image::RgbImage::from_pixel(4032, 3024, image::Rgb([40, 120, 210]));
        let mut phone_jpg = Vec::new();
        image::DynamicImage::ImageRgb8(phone_rgb)
            .write_to(
                &mut std::io::Cursor::new(&mut phone_jpg),
                image::ImageFormat::Jpeg,
            )
            .unwrap();
        let exif_payload: &[u8] = &[
            b'E', b'x', b'i', b'f', 0x00, 0x00, b'M', b'M', 0x00, 0x2A, 0x00, 0x00, 0x00, 0x08,
            0x00, 0x01, 0x01, 0x12, 0x00, 0x03, 0x00, 0x00, 0x00, 0x01, 0x00, 0x06, 0x00, 0x00,
            0x00, 0x00, 0x00, 0x00,
        ];
        let seg_len = (exif_payload.len() + 2) as u16;
        let mut phone_exif_jpg = Vec::with_capacity(phone_jpg.len() + exif_payload.len() + 4);
        phone_exif_jpg.extend_from_slice(&phone_jpg[0..2]);
        phone_exif_jpg.extend_from_slice(&[0xFF, 0xE1]);
        phone_exif_jpg.extend_from_slice(&seg_len.to_be_bytes());
        phone_exif_jpg.extend_from_slice(exif_payload);
        phone_exif_jpg.extend_from_slice(&phone_jpg[2..]);
        let phone_analysis =
            analyze_raster_image_and_thumbnail(&phone_exif_jpg, DEFAULT_THUMBNAIL_MAX_DIM).expect(
                "standard 12 MP EXIF-rotated phone JPEG must produce thumbnail and thumbhash",
            );
        assert_eq!((phone_analysis.width, phone_analysis.height), (3024, 4032));
        assert!(phone_analysis.thumbhash.is_some());
    }

    #[test]
    fn webp_non_animated_vp8x_forbids_anmf_alpha_promotion_desync_c1_p001() {
        // Crafted non-animated VP8X(16x16, alpha=1, animation=0) containing an illegal 1x1 ANMF
        // whose ALPH sub-chunk `image-webp::read_data()` would otherwise promote to top-level
        // `self.chunks[ALPH]` and decode at 16x16, desyncing into trailing meta-Huffman bytes!
        let mut anmf = Vec::new();
        // 1x1 ANMF header
        anmf.extend_from_slice(&[0u8; 16]);
        // 1x1 uncompressed ALPH (2 bytes)
        anmf.extend_from_slice(b"ALPH");
        anmf.extend_from_slice(&2u32.to_le_bytes());
        anmf.extend_from_slice(&[0x00, 0xff]);
        // Minimal 1x1 VP8 header
        let mut vp8_1x1 = [0u8; 14];
        vp8_1x1[0] = 4 << 5; // first_partition_size = 4
        vp8_1x1[3..6].copy_from_slice(&[0x9d, 0x01, 0x2a]);
        vp8_1x1[6..8].copy_from_slice(&1u16.to_le_bytes());
        vp8_1x1[8..10].copy_from_slice(&1u16.to_le_bytes());
        anmf.extend_from_slice(b"VP8 ");
        anmf.extend_from_slice(&(vp8_1x1.len() as u32).to_le_bytes());
        anmf.extend_from_slice(&vp8_1x1);

        let mut vp8_16x16 = [0u8; 14];
        vp8_16x16[0] = 4 << 5;
        vp8_16x16[3..6].copy_from_slice(&[0x9d, 0x01, 0x2a]);
        vp8_16x16[6..8].copy_from_slice(&16u16.to_le_bytes());
        vp8_16x16[8..10].copy_from_slice(&16u16.to_le_bytes());

        let mut body = Vec::new();
        body.extend_from_slice(b"WEBP");
        // VP8X: ALPHA=0x10, ANIMATION=0 (non-animated!), canvas=16x16 (15, 15)
        body.extend_from_slice(b"VP8X");
        body.extend_from_slice(&10u32.to_le_bytes());
        body.extend_from_slice(&[0x10, 0, 0, 0, 15, 0, 0, 15, 0, 0]);
        body.extend_from_slice(b"ANMF");
        body.extend_from_slice(&(anmf.len() as u32).to_le_bytes());
        body.extend_from_slice(&anmf);
        body.extend_from_slice(b"VP8 ");
        body.extend_from_slice(&(vp8_16x16.len() as u32).to_le_bytes());
        body.extend_from_slice(&vp8_16x16);

        let mut webp = Vec::with_capacity(8 + body.len());
        webp.extend_from_slice(b"RIFF");
        webp.extend_from_slice(&(body.len() as u32).to_le_bytes());
        webp.extend_from_slice(&body);

        assert!(probe_raster_image_dimensions(&webp).is_none());
        assert!(analyze_raster_image_metadata_fast(&webp).is_none());
        assert!(analyze_raster_image_and_thumbnail(&webp, 200).is_none());
    }

    #[test]
    fn webp_and_gif_multi_buffer_decoder_caps_reject_spikes_and_allow_12mp_rgb8() {
        struct BitWriter {
            bytes: Vec<u8>,
            cur: u64,
            nbits: u8,
        }
        impl BitWriter {
            fn push(&mut self, val: u32, n: u8) {
                self.cur |= u64::from(val) << self.nbits;
                self.nbits += n;
                while self.nbits >= 8 {
                    self.bytes.push((self.cur & 0xff) as u8);
                    self.cur >>= 8;
                    self.nbits -= 8;
                }
            }
            fn finish(mut self) -> Vec<u8> {
                if self.nbits > 0 {
                    self.bytes.push((self.cur & 0xff) as u8);
                }
                self.bytes
            }
        }
        let make_minimal_vp8l = |w: u32, h: u32, alpha: bool, implicit_dims: bool| -> Vec<u8> {
            let mut bw = BitWriter {
                bytes: Vec::new(),
                cur: 0,
                nbits: 0,
            };
            if !implicit_dims {
                bw.push(0x2f, 8);
                bw.push(w - 1, 14);
                bw.push(h - 1, 14);
                bw.push(u32::from(alpha), 1);
                bw.push(0, 3);
            }
            // No transforms (0), no color cache (0), no meta-huffman (0), 5 single-symbol trees (0).
            bw.push(0, 1);
            bw.push(0, 1);
            bw.push(0, 1);
            for _ in 0..5 {
                bw.push(1, 1); // simple = 1
                bw.push(0, 1); // num_symbols = 1
                bw.push(0, 1); // is_first_8bits = 0
                bw.push(0, 1); // sym0 = 0
            }
            bw.push(0, 16);
            bw.finish()
        };
        let wrap_riff = |body: &[u8]| -> Vec<u8> {
            let mut webp = Vec::with_capacity(8 + body.len());
            webp.extend_from_slice(b"RIFF");
            webp.extend_from_slice(&(body.len() as u32).to_le_bytes());
            webp.extend_from_slice(body);
            webp
        };
        let push_chunk = |body: &mut Vec<u8>, fourcc: &[u8; 4], data: &[u8]| {
            body.extend_from_slice(fourcc);
            body.extend_from_slice(&(data.len() as u32).to_le_bytes());
            body.extend_from_slice(data);
            if data.len() % 2 == 1 {
                body.push(0);
            }
        };
        let le24 = |v: u32| [v as u8, (v >> 8) as u8, (v >> 16) as u8];

        // 1. Crafted animated 4700x4700 VP8X(ANIM=1, ALPHA=0) + ANMF(VP8L):
        //    `decoded_bytes` = 63.2 MiB + `rgba_frame` (84.3 MiB) + `canvas` (84.3 MiB) = 231.7 MiB > 96 MiB.
        for dim in [4700u32, 3600u32] {
            let vp8l = make_minimal_vp8l(dim, dim, false, false);
            let mut anmf = Vec::new();
            anmf.extend_from_slice(&[0u8; 6]); // fx=0, fy=0
            anmf.extend_from_slice(&le24(dim - 1));
            anmf.extend_from_slice(&le24(dim - 1));
            anmf.extend_from_slice(&[0u8; 4]); // duration=0, flags=0
            push_chunk(&mut anmf, b"VP8L", &vp8l);

            let mut vp8x = Vec::with_capacity(10);
            vp8x.extend_from_slice(&[0x02, 0, 0, 0]); // ANIM=1, ALPHA=0
            vp8x.extend_from_slice(&le24(dim - 1));
            vp8x.extend_from_slice(&le24(dim - 1));

            let mut body = b"WEBP".to_vec();
            push_chunk(&mut body, b"VP8X", &vp8x);
            push_chunk(&mut body, b"ANIM", &[0u8; 6]);
            push_chunk(&mut body, b"ANMF", &anmf);
            let webp = wrap_riff(&body);

            let info = parse_webp_container(&webp, true)
                .expect("container parser must recognize animated WebP");
            assert!(info.is_animated);
            assert!(!info.has_alpha);
            assert!(info.is_lossless);
            assert!(
                decode_oriented_raster_guarded(&webp).is_none(),
                "animated {dim}x{dim} WebP must be rejected before decode"
            );
        }

        // 2. Crafted non-animated 4700x4700 VP8L without alpha:
        //    `decoded_bytes` (63.2 MiB) + internal RGBA decode buffer (84.3 MiB) = 147.5 MiB > 96 MiB.
        {
            let vp8l = make_minimal_vp8l(4700, 4700, false, false);
            let mut body = b"WEBP".to_vec();
            push_chunk(&mut body, b"VP8L", &vp8l);
            let webp = wrap_riff(&body);

            let info = parse_webp_container(&webp, true)
                .expect("container parser must recognize non-animated VP8L");
            assert!(!info.is_animated);
            assert!(!info.has_alpha);
            assert!(info.is_lossless);
            assert!(decode_oriented_raster_guarded(&webp).is_none());
        }

        // 3. Crafted 4096x4096 VP8X(ALPHA=1) + lossless ALPH + VP8:
        //    `decoded_bytes` (64 MiB) + YUV + lossless ALPH buffers (112 MiB) = 176 MiB > 96 MiB.
        {
            let mut vp8x = Vec::with_capacity(10);
            vp8x.extend_from_slice(&[0x10, 0, 0, 0]); // ALPHA=1, ANIM=0
            vp8x.extend_from_slice(&le24(4095));
            vp8x.extend_from_slice(&le24(4095));

            let mut alph = vec![0x01u8]; // compression = 1 (lossless)
            alph.extend_from_slice(&make_minimal_vp8l(4096, 4096, false, true));

            // Minimal valid VP8 keyframe header (4096x4096, 1 partition, first_partition_size = 4).
            let mut vp8 = [0u8; 14];
            vp8[0] = 4 << 5;
            vp8[3..6].copy_from_slice(&[0x9d, 0x01, 0x2a]);
            vp8[6..8].copy_from_slice(&4096u16.to_le_bytes());
            vp8[8..10].copy_from_slice(&4096u16.to_le_bytes());

            let mut body = b"WEBP".to_vec();
            push_chunk(&mut body, b"VP8X", &vp8x);
            push_chunk(&mut body, b"ALPH", &alph);
            push_chunk(&mut body, b"VP8 ", &vp8);
            let webp = wrap_riff(&body);

            let info = parse_webp_container(&webp, true)
                .expect("container parser must recognize VP8 + lossless ALPH");
            assert!(!info.is_animated);
            assert!(info.has_alpha);
            assert!(!info.is_lossless);
            assert!(info.has_lossless_alpha);
            assert!(decode_oriented_raster_guarded(&webp).is_none());
        }

        // 4. Crafted 4096x4096 & 3396x3396 GIFs with `left = 1` sub-frames:
        //    `GifDecoder::set_limits` receives `gif_frame_budget` (4/5 of remaining decode budget,
        //    leaving 1/5 for `gif 0.14.2::PixelConverter::buffer`), rejecting oversized sub-frame
        //    `frame_buffer` allocations while accurately reserving `1.25x` extra for smaller sub-frames.
        let make_gif = |sw: u16, sh: u16, left: u16, top: u16, fw: u16, fh: u16| -> Vec<u8> {
            let mut gif = Vec::new();
            gif.extend_from_slice(b"GIF89a");
            gif.extend_from_slice(&sw.to_le_bytes());
            gif.extend_from_slice(&sh.to_le_bytes());
            gif.extend_from_slice(&[0x80, 0x00, 0x00]); // 2-entry GCT
            gif.extend_from_slice(&[0, 0, 0, 255, 255, 255]); // GCT entries
            gif.push(0x2c); // Image Descriptor
            gif.extend_from_slice(&left.to_le_bytes());
            gif.extend_from_slice(&top.to_le_bytes());
            gif.extend_from_slice(&fw.to_le_bytes());
            gif.extend_from_slice(&fh.to_le_bytes());
            gif.push(0x00); // packed flags
            gif.push(0x02); // LZW min code size = 2
            gif.extend_from_slice(&[0x02, 0x44, 0x01, 0x00]); // Clear(4), px(0), EOI(5)
            gif.push(0x3b); // Trailer
            gif
        };
        let huge_subframe_gif = make_gif(4096, 4096, 1, 0, 4095, 4096);
        {
            use image::ImageDecoder as _;
            let dec = image::codecs::gif::GifDecoder::new(std::io::Cursor::new(&huge_subframe_gif))
                .expect("crafted 4096x4096 GIF header must parse");
            assert_eq!(dec.dimensions(), (4096, 4096));
        }
        assert!(
            decode_oriented_raster_guarded(&huge_subframe_gif).is_none(),
            "4096x4096 left=1 GIF must be rejected by GifDecoder limits"
        );

        // Round 6 #2: `3396x3396` `left = 1` sub-frame GIF (`decoded = 43.99 MiB`, `4/5` of
        // `remaining_decode_budget` = `35.20 MiB < 43.99 MiB`) must be rejected before allocation.
        let gif_3396_left1 = make_gif(3396, 3396, 1, 0, 3395, 3396);
        assert!(
            decode_oriented_raster_guarded(&gif_3396_left1).is_none(),
            "3396x3396 left=1 GIF must be rejected so frame_buffer + PixelConverter::buffer stays <= 96 MiB"
        );

        // Round 6 #2: `2896x2896` `left = 1` sub-frame GIF reserves `1.25x` extra (`~71.98 MiB`
        // total working budget) so 3 concurrent decodes cannot exceed the 192 MiB process cap.
        {
            let gif_2896_left1 = make_gif(2896, 2896, 1, 0, 1, 1);
            let (dec_2896, guard_2896) = decode_oriented_raster_guarded(&gif_2896_left1)
                .expect("valid 2896x2896 left=1 GIF fits within 96 MiB");
            assert_eq!((dec_2896.width(), dec_2896.height()), (2896, 2896));
            let decoded_2896 = 2896u64 * 2896 * 4;
            let expected_2896 = decoded_2896 + decoded_2896 + decoded_2896.div_ceil(4);
            assert_eq!(
                guard_2896.0, expected_2896,
                "2896x2896 GIF must reserve decoded + 1.25x extra (frame_buffer + 1/4 PixelConverter)"
            );
            assert!(
                guard_2896.0.saturating_mul(3) > MAX_PROCESS_RASTER_MEMORY_BYTES,
                "3 concurrent 2896x2896 GIFs must exceed 192 MiB process cap"
            );
        }

        // Round 6 #1: `VP8L` `LosslessDecoder` transform subimages (`size_bits = 2`) + 512
        // Meta-Huffman groups must be budgeted in `vp8l_extra_bytes` and `webp_decoder_extra_bytes`.
        {
            let make_vp8l_transforms_and_meta =
                |w: u32, h: u32, has_alpha: bool, num_groups: u16| -> Vec<u8> {
                    let mut bw = BitWriter {
                        bytes: Vec::new(),
                        cur: 0,
                        nbits: 0,
                    };
                    bw.push(0x2f, 8);
                    bw.push(w - 1, 14);
                    bw.push(h - 1, 14);
                    bw.push(u32::from(has_alpha), 1);
                    bw.push(0, 3); // version = 0

                    let push_const_subimage = |bw: &mut BitWriter, g: u8, r: u8| {
                        bw.push(0, 1); // color_cache = 0
                        // Tree 0 (green): single symbol `g`
                        bw.push(1, 1); // simple = 1
                        bw.push(0, 1); // num_symbols = 1
                        bw.push(1, 1); // is_first_8bits = 1
                        bw.push(u32::from(g), 8);
                        // Tree 1 (red): single symbol `r`
                        bw.push(1, 1);
                        bw.push(0, 1);
                        bw.push(1, 1);
                        bw.push(u32::from(r), 8);
                        // Trees 2, 3, 4 (blue, alpha, distance): single symbol 0
                        for _ in 0..3 {
                            bw.push(1, 1);
                            bw.push(0, 1);
                            bw.push(0, 1);
                            bw.push(0, 1);
                        }
                    };

                    // Transform 0 (PredictorTransform, size_bits = 2 -> sb = 0)
                    bw.push(1, 1);
                    bw.push(0, 2);
                    bw.push(0, 3);
                    push_const_subimage(&mut bw, 0, 0);

                    // Transform 1 (ColorTransform, size_bits = 2 -> sb = 0)
                    bw.push(1, 1);
                    bw.push(1, 2);
                    bw.push(0, 3);
                    push_const_subimage(&mut bw, 0, 0);

                    // End of transforms
                    bw.push(0, 1);
                    // Main image color cache = 0
                    bw.push(0, 1);
                    // Meta-Huffman: use_meta = 1, huffman_bits = 6 (hb = 4 -> 64x64 blocks)
                    bw.push(1, 1);
                    bw.push(4, 3);
                    let max_code = num_groups - 1;
                    push_const_subimage(&mut bw, (max_code & 0xff) as u8, (max_code >> 8) as u8);
                    // Padding bytes for trailing entropy header
                    bw.push(0, 16);
                    bw.finish()
                };

            // 1a. `3750x3750` opaque `VP8L` with `size_bits = 2` Predictor + Color transforms
            //     and 512 Meta-Huffman groups: decoded (40.2 MiB) + opaque RGBA (53.6 MiB) +
            //     vp8l_extra (~18.7 MiB) = ~112.5 MiB > 96 MiB -> REJECTED!
            let vp8l_3750 = make_vp8l_transforms_and_meta(3750, 3750, false, 512);
            let mut body_3750 = b"WEBP".to_vec();
            push_chunk(&mut body_3750, b"VP8L", &vp8l_3750);
            let webp_3750 = wrap_riff(&body_3750);
            let info_3750 = parse_webp_container(&webp_3750, true)
                .expect("parse 3750x3750 VP8L with transforms + 512 meta-Huffman");
            let expected_tx_3750 = 2 * 4 * 938u64 * 938;
            let expected_huff_3750 = 2 * 59u64 * 59 + 512 * 32 * 1024;
            assert_eq!(
                info_3750.vp8l_extra_bytes,
                expected_tx_3750 + expected_huff_3750
            );
            assert!(
                (3750u64 * 3750 * 3) + webp_decoder_extra_bytes(&info_3750, 3750 * 3750)
                    > MAX_RASTER_WORKING_BYTES
            );
            assert!(
                decode_oriented_raster_guarded(&webp_3750).is_none(),
                "3750x3750 opaque VP8L with transforms + 512 groups must be rejected"
            );

            // 1b. `2680x2680` opaque `VP8L` with transforms + 512 groups accurately budgets
            //     `vp8l_extra_bytes` so 4 concurrent decodes exceed 192 MiB.
            let vp8l_2680 = make_vp8l_transforms_and_meta(2680, 2680, false, 512);
            let mut body_2680 = b"WEBP".to_vec();
            push_chunk(&mut body_2680, b"VP8L", &vp8l_2680);
            let webp_2680 = wrap_riff(&body_2680);
            let info_2680 =
                parse_webp_container(&webp_2680, true).expect("parse 2680x2680 opaque VP8L");
            let expected_tx_2680 = 2 * 4 * 670u64 * 670;
            let expected_huff_2680 = 2 * 42u64 * 42 + 512 * 32 * 1024;
            assert_eq!(
                info_2680.vp8l_extra_bytes,
                expected_tx_2680 + expected_huff_2680
            );
            let peak_2680 =
                (2680u64 * 2680 * 3) + webp_decoder_extra_bytes(&info_2680, 2680 * 2680);
            assert!(peak_2680 <= MAX_RASTER_WORKING_BYTES);
            assert!(
                peak_2680.saturating_mul(4) > MAX_PROCESS_RASTER_MEMORY_BYTES,
                "4 concurrent 2680x2680 opaque VP8Ls must exceed 192 MiB process cap"
            );

            // 1c. `3200x3200` transparent `VP8L` with transforms + 512 groups accurately budgets
            //     `vp8l_extra_bytes` in `webp_decoder_extra_bytes`.
            let vp8l_3200 = make_vp8l_transforms_and_meta(3200, 3200, true, 512);
            let mut body_3200 = b"WEBP".to_vec();
            push_chunk(&mut body_3200, b"VP8L", &vp8l_3200);
            let webp_3200 = wrap_riff(&body_3200);
            let info_3200 =
                parse_webp_container(&webp_3200, true).expect("parse 3200x3200 transparent VP8L");
            let expected_tx_3200 = 2 * 4 * 800u64 * 800;
            let expected_huff_3200 = 2 * 50u64 * 50 + 512 * 32 * 1024;
            assert_eq!(
                info_3200.vp8l_extra_bytes,
                expected_tx_3200 + expected_huff_3200
            );
            assert_eq!(
                webp_decoder_extra_bytes(&info_3200, 3200 * 3200),
                info_3200.vp8l_extra_bytes
            );

            // 1d. Illegal `VP8X` + `VP8L` + trailing `ALPH` must be rejected (cannot wipe `vp8l_extra_bytes`).
            let mut body_vp8l_alph = b"WEBP".to_vec();
            let mut vp8x_hdr = vec![0x10u8, 0, 0, 0];
            vp8x_hdr.extend_from_slice(&le24(3199));
            vp8x_hdr.extend_from_slice(&le24(3199));
            push_chunk(&mut body_vp8l_alph, b"VP8X", &vp8x_hdr);
            push_chunk(&mut body_vp8l_alph, b"VP8L", &vp8l_3200);
            push_chunk(&mut body_vp8l_alph, b"ALPH", &[0x00, 0x00]);
            assert!(
                parse_webp_container(&wrap_riff(&body_vp8l_alph), true).is_none(),
                "VP8X + VP8L + trailing ALPH must fail closed"
            );
        }

        // Small valid sub-frame GIF (8x8 with 1x1 frame at left=1, top=1) still decodes cleanly.
        let small_subframe_gif = make_gif(8, 8, 1, 1, 1, 1);
        let (decoded_gif, _gif_guard) =
            decode_oriented_raster_guarded(&small_subframe_gif).expect("small sub-frame GIF");
        assert_eq!((decoded_gif.width(), decoded_gif.height()), (8, 8));

        // 5. Standard 12 MP (4032x3024) Rgb8 PNG still fits well within 96 MiB working cap.
        let rgb_12mp = image::RgbImage::from_pixel(4032, 3024, image::Rgb([32, 96, 192]));
        let mut png_12mp = std::io::Cursor::new(Vec::new());
        image::DynamicImage::ImageRgb8(rgb_12mp)
            .write_to(&mut png_12mp, image::ImageFormat::Png)
            .unwrap();
        let (decoded_12mp, _guard_12mp) = decode_oriented_raster_guarded(png_12mp.get_ref())
            .expect("standard 12 MP Rgb8 image must fit within MAX_RASTER_WORKING_BYTES");
        assert_eq!((decoded_12mp.width(), decoded_12mp.height()), (4032, 3024));
    }

    #[test]
    fn png_iccp_bomb_capped_and_progressive_or_multiscan_jpegs_budgeted() {
        use flate2::{Compression, write::ZlibEncoder};
        use std::io::Write as _;

        // 1. PNG with a ~16 MiB zlib-compressed `iCCP` bomb: `img_limits(2)` inside
        //    `into_decoder()` and `probe_dims_reader` caps internal chunk decompression at 2 MiB
        //    so `png 0.18.1` drops the oversized ICC profile without failing legitimate decode.
        let mut base_png = std::io::Cursor::new(Vec::new());
        image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
            2,
            2,
            image::Rgba([10, 20, 30, 255]),
        ))
        .write_to(&mut base_png, image::ImageFormat::Png)
        .unwrap();
        let raw_png = base_png.into_inner();
        let mut iccp_z = ZlibEncoder::new(Vec::new(), Compression::best());
        let zeros = vec![0u8; 1024 * 1024];
        for _ in 0..16 {
            iccp_z.write_all(&zeros).unwrap();
        }
        let compressed_iccp = iccp_z.finish().unwrap();
        let mut iccp_data = b"bomb\0\0".to_vec(); // name + NUL + compression method 0
        iccp_data.extend_from_slice(&compressed_iccp);

        let png_crc = |ctype: &[u8; 4], data: &[u8]| -> u32 {
            let mut crc: u32 = 0xFFFF_FFFF;
            for &b in ctype.iter().chain(data.iter()) {
                crc ^= u32::from(b);
                for _ in 0..8 {
                    crc = if crc & 1 != 0 {
                        (crc >> 1) ^ 0xEDB8_8320
                    } else {
                        crc >> 1
                    };
                }
            }
            !crc
        };
        // Insert `iCCP` immediately after PNG signature (8B) + IHDR chunk (4+4+13+4 = 25B).
        let ihdr_end = 8 + 25;
        let mut iccp_png = Vec::with_capacity(raw_png.len() + iccp_data.len() + 12);
        iccp_png.extend_from_slice(&raw_png[..ihdr_end]);
        iccp_png.extend_from_slice(&(iccp_data.len() as u32).to_be_bytes());
        iccp_png.extend_from_slice(b"iCCP");
        iccp_png.extend_from_slice(&iccp_data);
        iccp_png.extend_from_slice(&png_crc(b"iCCP", &iccp_data).to_be_bytes());
        iccp_png.extend_from_slice(&raw_png[ihdr_end..]);

        // Verify `ImageReader` with `img_limits(2)` skips the 16 MiB ICC profile instead of keeping it.
        {
            use image::{ImageDecoder as _, ImageReader};
            let mut rdr = ImageReader::new(std::io::Cursor::new(&iccp_png))
                .with_guessed_format()
                .unwrap();
            rdr.limits(img_limits(2));
            let mut dec = rdr.into_decoder().unwrap();
            assert!(
                dec.icc_profile().unwrap().is_none(),
                "16 MiB PNG iCCP chunk must be rejected by 2 MiB pre-decode limit"
            );
        }
        let probed = probe_raster_image_dimensions(&iccp_png).expect("probe dims with huge iCCP");
        assert_eq!((probed.width, probed.height), (2, 2));
        let (dec_iccp, _g_iccp) =
            decode_oriented_raster_guarded(&iccp_png).expect("decode PNG skipping huge iCCP");
        assert_eq!((dec_iccp.width(), dec_iccp.height()), (2, 2));

        // 2. Crafted progressive & multi-scan baseline JPEGs exceeding 96 MiB working cap via
        //    `zune-jpeg`'s full-frame `Vec<i16>` MCU buffers must be rejected before decode.
        let build_minimal_jpeg =
            |sof_marker: u8, w: u16, h: u16, comps: &[(u8, u8, u8)], sos_ns: u8| -> Vec<u8> {
                let mut out = vec![0xFF, 0xD8]; // SOI
                // DQT (table 0, all 1s)
                out.extend_from_slice(&[0xFF, 0xDB, 0x00, 0x43, 0x00]);
                out.extend_from_slice(&[1u8; 64]);
                // SOF0 / SOF2
                let sof_len = (8 + comps.len() * 3) as u16;
                out.extend_from_slice(&[0xFF, sof_marker]);
                out.extend_from_slice(&sof_len.to_be_bytes());
                out.push(8); // precision
                out.extend_from_slice(&h.to_be_bytes());
                out.extend_from_slice(&w.to_be_bytes());
                out.push(comps.len() as u8);
                for &(cid, hs, vs) in comps {
                    out.push(cid);
                    out.push((hs << 4) | vs);
                    out.push(0); // qt 0
                }
                // SOS
                let sos_len = (6 + usize::from(sos_ns) * 2) as u16;
                out.extend_from_slice(&[0xFF, 0xDA]);
                out.extend_from_slice(&sos_len.to_be_bytes());
                out.push(sos_ns);
                for &(cid, _, _) in comps.iter().take(usize::from(sos_ns)) {
                    out.push(cid);
                    out.push(0x00);
                }
                out.extend_from_slice(&[0x00, 0x3F, 0x00]);
                out.extend_from_slice(&[0xFF, 0xD9]); // EOI
                out
            };

        let cmyk_comps = [(1, 1, 1), (2, 1, 1), (3, 1, 1), (4, 1, 1)];
        // 4725x4725 4-component CMYK progressive (63.9 + 170.6 = 234.4 MiB > 96 MiB)
        let cmyk_prog = build_minimal_jpeg(0xC2, 4725, 4725, &cmyk_comps, 1);
        let cmyk_info = parse_jpeg_header_info(&cmyk_prog).expect("parse CMYK progressive header");
        assert!(cmyk_info.is_progressive);
        assert!(jpeg_decoder_extra_bytes(&cmyk_info) > 170 * 1024 * 1024);
        assert!(decode_oriented_raster_guarded(&cmyk_prog).is_none());

        // 4725x4725 4-component CMYK multi-scan baseline (SOF0 with Ns=1 < 4)
        let cmyk_multiscan = build_minimal_jpeg(0xC0, 4725, 4725, &cmyk_comps, 1);
        let cmyk_ms_info =
            parse_jpeg_header_info(&cmyk_multiscan).expect("parse CMYK multi-scan header");
        assert!(!cmyk_ms_info.is_progressive);
        assert_eq!(cmyk_ms_info.first_sos_components, 1);
        assert!(jpeg_decoder_extra_bytes(&cmyk_ms_info) > 170 * 1024 * 1024);
        assert!(decode_oriented_raster_guarded(&cmyk_multiscan).is_none());

        // 3400x3400 4-component CMYK progressive (33.1 + 88.2 = 121.3 MiB > 96 MiB)
        let cmyk_3400 = build_minimal_jpeg(0xC2, 3400, 3400, &cmyk_comps, 1);
        assert!(decode_oriented_raster_guarded(&cmyk_3400).is_none());

        // 4725x4725 3-component YCbCr 4:4:4 and 4:2:0 progressive
        let ycbcr_444 = [(1, 1, 1), (2, 1, 1), (3, 1, 1)];
        let ycbcr_420 = [(1, 2, 2), (2, 1, 1), (3, 1, 1)];
        assert!(
            decode_oriented_raster_guarded(&build_minimal_jpeg(0xC2, 4725, 4725, &ycbcr_444, 1))
                .is_none()
        );
        assert!(
            decode_oriented_raster_guarded(&build_minimal_jpeg(0xC2, 4725, 4725, &ycbcr_420, 1))
                .is_none()
        );

        // 6000x6000 1-component Luma progressive (34.3 + 68.7 = 103.0 MiB > 96 MiB)
        let luma_6000 = build_minimal_jpeg(0xC2, 6000, 6000, &[(1, 1, 1)], 1);
        let luma_info = parse_jpeg_header_info(&luma_6000).expect("parse Luma progressive header");
        assert!(jpeg_decoder_extra_bytes(&luma_info) > 68 * 1024 * 1024);
        assert!(decode_oriented_raster_guarded(&luma_6000).is_none());

        // Standard 12 MP (4032x3024) 4:2:0 progressive photo fits within 96 MiB (`34.9 + 34.9 = 69.8 MiB`).
        let prog_12mp_hdr = build_minimal_jpeg(0xC2, 4032, 3024, &ycbcr_420, 1);
        let prog_12mp_info = parse_jpeg_header_info(&prog_12mp_hdr).expect("12 MP progressive");
        let prog_12mp_extra = jpeg_decoder_extra_bytes(&prog_12mp_info);
        assert!(
            (4032u64 * 3024 * 3) + prog_12mp_extra <= MAX_RASTER_WORKING_BYTES,
            "12 MP 4:2:0 progressive photo must fit in 96 MiB working cap (extra={prog_12mp_extra})"
        );

        // Single-scan baseline interleaved JPEG keeps `decoder_extra_bytes == 0` and decodes cleanly.
        let mut baseline_jpeg = std::io::Cursor::new(Vec::new());
        image::DynamicImage::ImageRgb8(image::RgbImage::from_pixel(
            64,
            48,
            image::Rgb([80, 120, 200]),
        ))
        .write_to(&mut baseline_jpeg, image::ImageFormat::Jpeg)
        .unwrap();
        let base_info =
            parse_jpeg_header_info(baseline_jpeg.get_ref()).expect("parse real baseline JPEG");
        assert!(!base_info.is_progressive);
        assert_eq!(jpeg_decoder_extra_bytes(&base_info), 0);
        let (dec_jpg, _g_jpg) =
            decode_oriented_raster_guarded(baseline_jpeg.get_ref()).expect("decode baseline JPEG");
        assert_eq!((dec_jpg.width(), dec_jpg.height()), (64, 48));

        // 3. Round 3 #2: JPEG header pre-scanner MUST reject `zune-jpeg 0.5.15` marker framing
        //    differentials (`0x01` TEM / `0xD0..=0xD8` RST/SOI and `APP0` with `seg_len == 6`),
        //    duplicate SOF, and inexact segment lengths.
        let make_sof_and_sos =
            |sof_marker: u8, w: u16, h: u16, comps: &[(u8, u8, u8)], sos_ns: u8| -> Vec<u8> {
                let mut seg = Vec::new();
                let sof_len = (8 + comps.len() * 3) as u16;
                seg.extend_from_slice(&[0xFF, sof_marker]);
                seg.extend_from_slice(&sof_len.to_be_bytes());
                seg.push(8);
                seg.extend_from_slice(&h.to_be_bytes());
                seg.extend_from_slice(&w.to_be_bytes());
                seg.push(comps.len() as u8);
                for &(cid, hs, vs) in comps {
                    seg.push(cid);
                    seg.push((hs << 4) | vs);
                    seg.push(0);
                }
                let sos_len = (6 + usize::from(sos_ns) * 2) as u16;
                seg.extend_from_slice(&[0xFF, 0xDA]);
                seg.extend_from_slice(&sos_len.to_be_bytes());
                seg.push(sos_ns);
                for &(cid, _, _) in comps.iter().take(usize::from(sos_ns)) {
                    seg.push(cid);
                    seg.push(0x00);
                }
                seg.extend_from_slice(&[0x00, 0x3F, 0x00]);
                seg
            };
        let fake_baseline = make_sof_and_sos(0xC0, 4725, 4725, &cmyk_comps, 4);
        let real_prog_tail = &build_minimal_jpeg(0xC2, 4725, 4725, &cmyk_comps, 1)[2..];

        // 3a. Standalone `FF D0` (`RST0`), `FF 01` (`TEM`), and nested `FF D8` (`SOI`) differential.
        for bad_standalone in [0xD0u8, 0x01, 0xD8] {
            let mut diff_jpeg = vec![0xFF, 0xD8, 0xFF, bad_standalone];
            diff_jpeg.extend_from_slice(&fake_baseline);
            diff_jpeg.resize(diff_jpeg.len() + 65_434, 0);
            diff_jpeg.extend_from_slice(real_prog_tail);
            assert!(
                parse_jpeg_header_info(&diff_jpeg).is_none(),
                "standalone marker 0x{bad_standalone:02X} differential must fail closed"
            );
            assert!(decode_oriented_raster_guarded(&diff_jpeg).is_none());
        }

        // 3b. `APP0` (`0xE0`) with `seg_len == 6` 1-byte over-read differential.
        {
            let mut app0_diff = vec![0xFF, 0xD8];
            app0_diff.extend_from_slice(&[0xFF, 0xE0, 0x00, 0x06, 0x00, 0x00, 0x00, 0x00]);
            app0_diff.extend_from_slice(&[0xFF, 0xFE, 0x00, 0x04, 0xFF, 0xFE]);
            app0_diff.extend_from_slice(&[0xFF, 0xE0, 0x00, 0x02]);
            app0_diff.extend_from_slice(&fake_baseline);
            app0_diff.resize(app0_diff.len() + 65_462, 0);
            app0_diff.extend_from_slice(real_prog_tail);
            assert!(
                parse_jpeg_header_info(&app0_diff).is_none(),
                "APP0 seg_len==6 differential must fail closed"
            );
            assert!(decode_oriented_raster_guarded(&app0_diff).is_none());
        }

        // 3c. Duplicate SOF and inexact DRI/SOS lengths must fail closed.
        {
            let mut dup_sof = vec![0xFF, 0xD8];
            dup_sof.extend_from_slice(&fake_baseline[..22]); // first SOF0
            dup_sof.extend_from_slice(&fake_baseline); // duplicate SOF0 + SOS
            dup_sof.extend_from_slice(&[0xFF, 0xD9]);
            assert!(parse_jpeg_header_info(&dup_sof).is_none());

            let mut bad_dri = vec![0xFF, 0xD8, 0xFF, 0xDD, 0x00, 0x05, 0x00, 0x01, 0x00];
            bad_dri.extend_from_slice(&fake_baseline);
            bad_dri.extend_from_slice(&[0xFF, 0xD9]);
            assert!(parse_jpeg_header_info(&bad_dri).is_none());
        }

        // 4. Round 3 #3: Pre-`into_decoder()` caps on JPEG Extended XMP metadata (>2 MiB),
        //    JPEG `input` buffer copy accounting, and GIF Application Extension XMP+ICC (>2 MiB).
        {
            // 4a. `1x1` JPEG with >2 MiB of `APP1` Extended XMP segments rejected before `into_decoder()`.
            let mut xmp_jpeg = vec![0xFF, 0xD8];
            let chunk_payload = vec![b'X'; 60_000];
            for _ in 0..36 {
                // 36 * 60_000 = 2.16 MiB > MAX_RASTER_METADATA_BYTES (2 MiB)
                xmp_jpeg.extend_from_slice(&[0xFF, 0xE1]);
                xmp_jpeg.extend_from_slice(&((chunk_payload.len() + 2) as u16).to_be_bytes());
                xmp_jpeg.extend_from_slice(&chunk_payload);
            }
            xmp_jpeg.extend_from_slice(&build_minimal_jpeg(0xC0, 1, 1, &[(1, 1, 1)], 1)[2..]);
            assert!(
                parse_jpeg_header_info(&xmp_jpeg).is_none(),
                ">2 MiB cumulative JPEG APP1 metadata must be rejected pre-decode"
            );
            assert!(decode_oriented_raster_guarded(&xmp_jpeg).is_none());

            // 4b. `4725x4725` baseline JPEG whose file size pushes `decoded_bytes + bytes.len()`
            //     above `MAX_RASTER_WORKING_BYTES` (63.87 MiB + 34 MiB = 97.87 MiB > 96 MiB)
            //     is rejected BEFORE `JpegDecoder::new` copies `input` into a `Vec<u8>`.
            let mut huge_baseline = build_minimal_jpeg(0xC0, 4725, 4725, &ycbcr_444, 3);
            huge_baseline.resize(34 * 1024 * 1024, 0x00);
            assert!(parse_jpeg_header_info(&huge_baseline).is_some());
            assert!(
                decode_oriented_raster_guarded(&huge_baseline).is_none(),
                "baseline JPEG with decoded_bytes + input_copy > 96 MiB must be rejected pre-decode"
            );

            // 4c. `1x1` GIF with >2 MiB of `0x21 0xFF` Application Extension payload (XMP + ICC)
            //     is rejected BEFORE `GifDecoder::new` allocates unbudgeted metadata vectors.
            let mut xmp_gif = Vec::new();
            xmp_gif.extend_from_slice(b"GIF89a");
            xmp_gif.extend_from_slice(&1u16.to_le_bytes());
            xmp_gif.extend_from_slice(&1u16.to_le_bytes());
            xmp_gif.extend_from_slice(&[0x80, 0x00, 0x00, 0, 0, 0, 255, 255, 255]);
            // Application Extension `XMP DataXMP` carrying >2 MiB of sub-blocks.
            xmp_gif.extend_from_slice(&[0x21, 0xFF, 11]);
            xmp_gif.extend_from_slice(b"XMP DataXMP");
            let sub = [b'A'; 255];
            for _ in 0..8_500 {
                // 8500 * 255 = 2.17 MiB > 2 MiB
                xmp_gif.push(255);
                xmp_gif.extend_from_slice(&sub);
            }
            xmp_gif.push(0x00); // end of extension
            // Valid 1x1 Image Descriptor + LZW + Trailer
            xmp_gif
                .extend_from_slice(&[0x2C, 0, 0, 0, 0, 1, 0, 1, 0, 0, 2, 2, 0x44, 0x01, 0, 0x3B]);
            assert!(
                parse_gif_header_info(&xmp_gif).is_none(),
                ">2 MiB GIF Application Extension metadata must be rejected pre-decode"
            );
            assert!(decode_oriented_raster_guarded(&xmp_gif).is_none());

            // 4d. Valid animated GIF with NETSCAPE2.0 + Comment + GCE extensions passes pre-scan.
            let mut valid_gif = Vec::new();
            valid_gif.extend_from_slice(b"GIF89a");
            valid_gif.extend_from_slice(&2u16.to_le_bytes());
            valid_gif.extend_from_slice(&2u16.to_le_bytes());
            valid_gif.extend_from_slice(&[0x80, 0x00, 0x00, 0, 0, 0, 255, 255, 255]);
            valid_gif.extend_from_slice(&[0x21, 0xFF, 11]);
            valid_gif.extend_from_slice(b"NETSCAPE2.0");
            valid_gif.extend_from_slice(&[3, 1, 0, 0, 0]); // loop forever + terminator
            valid_gif.extend_from_slice(&[0x21, 0xFE, 4, b't', b'e', b's', b't', 0]); // comment
            valid_gif.extend_from_slice(&[0x21, 0xF9, 4, 0, 10, 0, 0, 0]); // GCE
            valid_gif.extend_from_slice(&[
                0x2C, 0, 0, 0, 0, 2, 0, 2, 0, 0, 2, 3, 0x04, 0x80, 0x02, 0, 0x3B,
            ]);
            assert_eq!(parse_gif_header_info(&valid_gif), Some((2, 2)));
            let (dec_valid_gif, _g_valid_gif) = decode_oriented_raster_guarded(&valid_gif)
                .expect("valid GIF with small extensions");
            assert_eq!((dec_valid_gif.width(), dec_valid_gif.height()), (2, 2));
        }

        // 5. Round 4 #1: Lossy `VP8 ` partition buffer (`buf` + `chunks` in `Vp8Decoder::init_partitions`)
        //    must be budgeted in `webp_decoder_extra_bytes` for both top-level `VP8 ` and animated
        //    frame-0 `ANMF(VP8 )` containers.
        {
            let make_vp8_payload = |w: u16, h: u16, total_len: usize| -> Vec<u8> {
                let mut vp8 = vec![0u8; total_len.max(14)];
                // frame_tag: keyframe(0), version(0), show_frame(1), first_partition_size = 4
                let tag: u32 = (1 << 4) | (4 << 5);
                vp8[0] = (tag & 0xff) as u8;
                vp8[1] = ((tag >> 8) & 0xff) as u8;
                vp8[2] = ((tag >> 16) & 0xff) as u8;
                vp8[3..6].copy_from_slice(&[0x9d, 0x01, 0x2a]);
                vp8[6..8].copy_from_slice(&w.to_le_bytes());
                vp8[8..10].copy_from_slice(&h.to_le_bytes());
                vp8
            };
            let wrap_webp_chunk = |fourcc: &[u8; 4], data: &[u8]| -> Vec<u8> {
                let padded = data.len() + (data.len() & 1);
                let mut out = Vec::with_capacity(12 + 8 + padded);
                out.extend_from_slice(b"RIFF");
                out.extend_from_slice(&((4 + 8 + padded) as u32).to_le_bytes());
                out.extend_from_slice(b"WEBP");
                out.extend_from_slice(fourcc);
                out.extend_from_slice(&(data.len() as u32).to_le_bytes());
                out.extend_from_slice(data);
                if data.len() & 1 == 1 {
                    out.push(0);
                }
                out
            };

            // 5a. 64 MiB `1x1` standalone lossy `VP8 ` WebP (2x = 128 MiB > 96 MiB cap).
            let vp8_1x1_64m = wrap_webp_chunk(b"VP8 ", &make_vp8_payload(1, 1, 64 * 1024 * 1024));
            let info_64m =
                parse_webp_container(&vp8_1x1_64m, true).expect("parse 64 MiB 1x1 VP8 container");
            assert_eq!(info_64m.vp8_chunk_bytes, 64 * 1024 * 1024);
            assert!(webp_decoder_extra_bytes(&info_64m, 1) >= 128 * 1024 * 1024);
            assert!(decode_oriented_raster_guarded(&vp8_1x1_64m).is_none());

            // 5b. 33 MiB `1x1` standalone lossy `VP8 ` WebP (next_pow2(33M)=64M + 33M = 97M > 96M).
            let vp8_1x1_33m = wrap_webp_chunk(b"VP8 ", &make_vp8_payload(1, 1, 33 * 1024 * 1024));
            let info_33m =
                parse_webp_container(&vp8_1x1_33m, true).expect("parse 33 MiB 1x1 VP8 container");
            assert!(webp_decoder_extra_bytes(&info_33m, 1) > MAX_RASTER_WORKING_BYTES);
            assert!(decode_oriented_raster_guarded(&vp8_1x1_33m).is_none());

            // 5c. 64 MiB `4000x4000` opaque lossy `VP8 ` WebP.
            let vp8_4k_64m =
                wrap_webp_chunk(b"VP8 ", &make_vp8_payload(4000, 4000, 64 * 1024 * 1024));
            assert!(decode_oriented_raster_guarded(&vp8_4k_64m).is_none());

            // 5d. 64 MiB `1x1` animated `VP8X(ANIM=1) + ANIM + ANMF(VP8 )` frame 0.
            let vp8_sub = make_vp8_payload(1, 1, 64 * 1024 * 1024);
            let mut anmf = Vec::with_capacity(16 + 8 + vp8_sub.len());
            anmf.extend_from_slice(&[0u8; 16]); // fx=0, fy=0, fw=1, fh=1, dur=0, flags=0
            anmf.extend_from_slice(b"VP8 ");
            anmf.extend_from_slice(&(vp8_sub.len() as u32).to_le_bytes());
            anmf.extend_from_slice(&vp8_sub);
            let mut body = b"WEBP".to_vec();
            body.extend_from_slice(b"VP8X");
            body.extend_from_slice(&10u32.to_le_bytes());
            body.extend_from_slice(&[0x02, 0, 0, 0, 0, 0, 0, 0, 0, 0]); // ANIM=1, 1x1
            body.extend_from_slice(b"ANIM");
            body.extend_from_slice(&6u32.to_le_bytes());
            body.extend_from_slice(&[0u8; 6]);
            body.extend_from_slice(b"ANMF");
            body.extend_from_slice(&(anmf.len() as u32).to_le_bytes());
            body.extend_from_slice(&anmf);
            let mut anim_vp8 = Vec::with_capacity(8 + body.len());
            anim_vp8.extend_from_slice(b"RIFF");
            anim_vp8.extend_from_slice(&(body.len() as u32).to_le_bytes());
            anim_vp8.extend_from_slice(&body);
            let anim_info =
                parse_webp_container(&anim_vp8, true).expect("parse animated ANMF(VP8) container");
            assert!(anim_info.is_animated);
            assert_eq!(anim_info.vp8_chunk_bytes, 64 * 1024 * 1024);
            assert!(webp_decoder_extra_bytes(&anim_info, 1) >= 128 * 1024 * 1024);
            assert!(decode_oriented_raster_guarded(&anim_vp8).is_none());

            // 5e. Round 5 #1: Power-of-two boundary `default_read_to_end` doubling (`PROBE_SIZE=32`).
            //     Payloads of `32 MiB - 16 B` (`33_554_416`) and `32 MiB` (`33_554_432`) double
            //     `buf` to `64 MiB` while `chunks` holds `32 MiB` (`>= 64 MiB + chunk_len`).
            let make_anim_vp8 = |w: u16, h: u16, chunk_len: usize| -> Vec<u8> {
                let le24 = |v: u32| [v as u8, (v >> 8) as u8, (v >> 16) as u8];
                let vp8_sub = make_vp8_payload(w, h, chunk_len);
                let mut anmf = Vec::with_capacity(16 + 8 + vp8_sub.len());
                anmf.extend_from_slice(&[0u8; 6]); // fx=0, fy=0
                anmf.extend_from_slice(&le24(u32::from(w) - 1));
                anmf.extend_from_slice(&le24(u32::from(h) - 1));
                anmf.extend_from_slice(&[0u8; 4]); // dur=0, flags=0
                anmf.extend_from_slice(b"VP8 ");
                anmf.extend_from_slice(&(vp8_sub.len() as u32).to_le_bytes());
                anmf.extend_from_slice(&vp8_sub);
                let mut body = b"WEBP".to_vec();
                body.extend_from_slice(b"VP8X");
                body.extend_from_slice(&10u32.to_le_bytes());
                body.extend_from_slice(&[0x02, 0, 0, 0]); // ANIM=1
                body.extend_from_slice(&le24(u32::from(w) - 1));
                body.extend_from_slice(&le24(u32::from(h) - 1));
                body.extend_from_slice(b"ANIM");
                body.extend_from_slice(&6u32.to_le_bytes());
                body.extend_from_slice(&[0u8; 6]);
                body.extend_from_slice(b"ANMF");
                body.extend_from_slice(&(anmf.len() as u32).to_le_bytes());
                body.extend_from_slice(&anmf);
                let mut out = Vec::with_capacity(8 + body.len());
                out.extend_from_slice(b"RIFF");
                out.extend_from_slice(&(body.len() as u32).to_le_bytes());
                out.extend_from_slice(&body);
                out
            };

            const THIRTY_TWO_MIB: usize = 32 * 1024 * 1024;
            for chunk_len in [THIRTY_TWO_MIB - 16, THIRTY_TWO_MIB] {
                let expected_min_extra = (64 * 1024 * 1024u64) + (chunk_len as u64);

                // Standalone 1x1 & 2350x2350 lossy VP8
                let vp8_1x1 = wrap_webp_chunk(b"VP8 ", &make_vp8_payload(1, 1, chunk_len));
                let info_1x1 =
                    parse_webp_container(&vp8_1x1, true).expect("parse 1x1 32 MiB boundary VP8");
                assert_eq!(info_1x1.vp8_chunk_bytes, chunk_len as u64);
                assert!(
                    webp_decoder_extra_bytes(&info_1x1, 1) >= expected_min_extra,
                    "1x1 standalone VP8 ({chunk_len} B) must budget 64 MiB buf + chunk_len"
                );
                if chunk_len == THIRTY_TWO_MIB {
                    assert!(decode_oriented_raster_guarded(&vp8_1x1).is_none());
                }

                let vp8_2350 = wrap_webp_chunk(b"VP8 ", &make_vp8_payload(2350, 2350, chunk_len));
                let info_2350 = parse_webp_container(&vp8_2350, true)
                    .expect("parse 2350x2350 32 MiB boundary VP8");
                assert!(webp_decoder_extra_bytes(&info_2350, 2350 * 2350) >= expected_min_extra);
                assert!(
                    decode_oriented_raster_guarded(&vp8_2350).is_none(),
                    "2350x2350 standalone VP8 ({chunk_len} B) must be rejected"
                );

                // Animated ANMF frame 0 (1x1 & 2350x2350)
                let anim_1x1 = make_anim_vp8(1, 1, chunk_len);
                let anim_info_1x1 = parse_webp_container(&anim_1x1, true)
                    .expect("parse 1x1 animated 32 MiB boundary VP8");
                assert_eq!(anim_info_1x1.vp8_chunk_bytes, chunk_len as u64);
                assert!(webp_decoder_extra_bytes(&anim_info_1x1, 1) >= expected_min_extra);
                if chunk_len == THIRTY_TWO_MIB {
                    assert!(decode_oriented_raster_guarded(&anim_1x1).is_none());
                }

                let anim_2350 = make_anim_vp8(2350, 2350, chunk_len);
                let anim_info_2350 = parse_webp_container(&anim_2350, true)
                    .expect("parse 2350x2350 animated 32 MiB boundary VP8");
                assert!(
                    webp_decoder_extra_bytes(&anim_info_2350, 2350 * 2350) >= expected_min_extra
                );
                assert!(
                    decode_oriented_raster_guarded(&anim_2350).is_none(),
                    "2350x2350 animated ANMF(VP8) ({chunk_len} B) must be rejected"
                );
            }
        }

        // 6. Round 4 #2: Post-`SOS` `APP1`/`APP2`/`APP13` metadata segments in both progressive
        //    (`SOF2`) and baseline (`SOF0`) JPEGs must be counted toward the 2 MiB metadata cap,
        //    while valid multi-scan progressive JPEGs and post-`EOI` trailers still pass.
        {
            let append_app_segments =
                |dst: &mut Vec<u8>, marker: u8, count: usize, payload_len: usize| {
                    let payload = vec![b'M'; payload_len];
                    for _ in 0..count {
                        dst.extend_from_slice(&[0xFF, marker]);
                        dst.extend_from_slice(&((payload_len + 2) as u16).to_be_bytes());
                        dst.extend_from_slice(&payload);
                    }
                };

            // 6a. Progressive (`SOF2`) `1x1` JPEG with >2 MiB post-`SOS` `APP1` Extended XMP.
            let mut prog_post_app1 = build_minimal_jpeg(0xC2, 1, 1, &[(1, 1, 1)], 1);
            prog_post_app1.truncate(prog_post_app1.len() - 2); // strip EOI
            prog_post_app1.extend_from_slice(&[0x12, 0xFF, 0x00, 0x34, 0xFF, 0xD0]); // entropy + stuffed 0xFF + RST0
            append_app_segments(&mut prog_post_app1, 0xE1, 36, 60_000); // 2.16 MiB > 2 MiB
            prog_post_app1.extend_from_slice(&[0xFF, 0xD9]);
            assert!(
                parse_jpeg_header_info(&prog_post_app1).is_none(),
                "progressive JPEG with >2 MiB post-SOS APP1 must fail closed"
            );
            assert!(decode_oriented_raster_guarded(&prog_post_app1).is_none());

            // 6b. Progressive (`SOF2`) `1x1` JPEG with >2 MiB post-`SOS` `APP2` ICC/Gain Map.
            let mut prog_post_app2 = build_minimal_jpeg(0xC2, 1, 1, &[(1, 1, 1)], 1);
            prog_post_app2.truncate(prog_post_app2.len() - 2);
            append_app_segments(&mut prog_post_app2, 0xE2, 36, 60_000);
            prog_post_app2.extend_from_slice(&[0xFF, 0xD9]);
            assert!(
                parse_jpeg_header_info(&prog_post_app2).is_none(),
                "progressive JPEG with >2 MiB post-SOS APP2 must fail closed"
            );
            assert!(decode_oriented_raster_guarded(&prog_post_app2).is_none());

            // 6c. Single-scan baseline (`SOF0`) `1x1` JPEG with >2 MiB post-`SOS` `APP2` segments.
            let mut base_post_app2 = build_minimal_jpeg(0xC0, 1, 1, &[(1, 1, 1)], 1);
            base_post_app2.truncate(base_post_app2.len() - 2);
            base_post_app2.extend_from_slice(&[0x55, 0xAA]);
            append_app_segments(&mut base_post_app2, 0xE2, 36, 60_000);
            base_post_app2.extend_from_slice(&[0xFF, 0xD9]);
            assert!(
                parse_jpeg_header_info(&base_post_app2).is_none(),
                "baseline JPEG with >2 MiB post-SOS APP2 must fail closed"
            );
            assert!(decode_oriented_raster_guarded(&base_post_app2).is_none());

            // 6d. Cumulative pre-`SOS` (1.2 MiB) + post-`SOS` (1.2 MiB) = 2.4 MiB > 2 MiB fails closed.
            let mut split_meta = vec![0xFF, 0xD8];
            append_app_segments(&mut split_meta, 0xE1, 20, 60_000); // 1.2 MiB pre-SOS
            let body = build_minimal_jpeg(0xC2, 1, 1, &[(1, 1, 1)], 1);
            split_meta.extend_from_slice(&body[2..body.len() - 2]);
            append_app_segments(&mut split_meta, 0xE2, 20, 60_000); // 1.2 MiB post-SOS
            split_meta.extend_from_slice(&[0xFF, 0xD9]);
            assert!(parse_jpeg_header_info(&split_meta).is_none());

            // 6e. Valid multi-scan progressive JPEG with inter-scan DHT + SOS + RST0 + byte-stuffed
            //     0xFF 0x00 and post-EOI trailing payload still parses cleanly.
            let mut valid_prog = build_minimal_jpeg(0xC2, 16, 16, &[(1, 1, 1)], 1);
            valid_prog.truncate(valid_prog.len() - 2);
            valid_prog.extend_from_slice(&[0xAB, 0xFF, 0x00, 0xFF, 0xD0, 0xCD]);
            // Small inter-scan APP2 (100 B) + second SOS + entropy + EOI + trailing bytes.
            append_app_segments(&mut valid_prog, 0xE2, 1, 100);
            valid_prog
                .extend_from_slice(&[0xFF, 0xDA, 0x00, 0x08, 0x01, 0x01, 0x00, 0x01, 0x3F, 0x00]);
            valid_prog.extend_from_slice(&[0xEF, 0xFF, 0xD9]);
            // Trailing UltraHDR-style bytes AFTER EOI are ignored by the marker scanner.
            append_app_segments(&mut valid_prog, 0xE1, 40, 60_000);
            let valid_prog_info = parse_jpeg_header_info(&valid_prog)
                .expect("valid multi-scan progressive JPEG with post-EOI trailer must pass");
            assert!(valid_prog_info.is_progressive);
            assert_eq!((valid_prog_info.width, valid_prog_info.height), (16, 16));
        }
    }
}
