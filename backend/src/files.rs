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

fn probe_dims_reader<R: std::io::BufRead + std::io::Seek>(reader: R) -> Option<ImageMetadata> {
    use image::{ImageDecoder, ImageReader, metadata::Orientation as Or};
    let mut rdr = ImageReader::new(reader).with_guessed_format().ok()?;
    rdr.limits(img_limits(16));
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
    pub fn probe_raster_image_dimensions(b: &[u8]) -> Option<ImageMetadata> => probe_dims_reader(std::io::Cursor::new(b));
    pub fn probe_raster_image_dimensions_from_path(p: &Path) -> Option<ImageMetadata> => probe_dims_reader(std::io::BufReader::new(std::fs::File::open(p).ok()?));
    pub fn analyze_raster_image_metadata_fast(b: &[u8]) -> Option<ImageMetadata> => meta_from_decoded(&decode_oriented_raster(b)?);
    pub fn generate_raster_thumbnail(b: &[u8]) -> Option<(Vec<u8>, &'static str)> => generate_bounded_webp_thumbnail(b, DEFAULT_THUMBNAIL_MAX_DIM);
    pub fn generate_bounded_webp_thumbnail(b: &[u8], d: u32) -> Option<(Vec<u8>, &'static str)> => Some((resize_and_encode_webp(decode_oriented_raster(b)?, d)?, "image/webp"));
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
    pub fn analyze_raster_image_and_thumbnail(bytes: &[u8], max_dim: u32) -> Option<RasterImageAnalysis> => { let dec = decode_oriented_raster(bytes)?; let m = meta_from_decoded(&dec)?; Some(RasterImageAnalysis { width: m.width, height: m.height, thumbhash: m.thumbhash, thumbnail_bytes: resize_and_encode_webp(dec, max_dim)?, thumbnail_mime: "image/webp" }) };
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
        err_if! { n.is_empty() || matches!(n, "." | "..") || n.chars().count() > 255 || n.contains(['/', '\\']) || n.chars().any(char::is_control) => bad_err("file_name_length", "文件名不合法，需在 1–255 个字符之间且不含路径分隔符或控制字符"); }
        let low = n.to_ascii_lowercase();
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
        match base.as_str() {
            "" | "application/octet-stream" | "binary/octet-stream" => Ok(infer_mime_from_filename(fname).into()),
            _ if is_valid_mime(&base) => Ok(base),
            _ => Err(bad_err("file_type_unsupported", "不支持的文件类型")),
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
        if !BUSY.swap(true, Ordering::AcqRel) {
            tokio::spawn(async move { let _ = flush_deleted_storage_objects(&state, 64).await; BUSY.store(false, Ordering::Release); });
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
    fn decode_oriented_raster(bytes: &[u8]) -> Option<image::DynamicImage> => {
        use image::{ImageDecoder, ImageReader};
        let mut rdr = ImageReader::new(std::io::Cursor::new(bytes)).with_guessed_format().ok()?;
        let mut lim = img_limits(128);
        rdr.limits(lim.clone());
        let mut dec = rdr.into_decoder().ok()?;
        let (w, h) = dec.dimensions();
        if w == 0 || h == 0 || u64::from(w) * u64::from(h) > 64_000_000 { return None; }
        lim.reserve(dec.total_bytes()).ok()?;
        let orient = dec.orientation().ok();
        let mut img = image::DynamicImage::from_decoder(dec).ok()?;
        if let Some(o) = orient { img.apply_orientation(o); }
        (img.width() > 0 && img.height() > 0).then_some(img)
    };
    fn meta_from_decoded(img: &image::DynamicImage) -> Option<ImageMetadata> => {
        let (wu, hu) = (img.width(), img.height());
        let tiny = if wu > 32 || hu > 32 { img.resize(32, 32, image::imageops::FilterType::Triangle).to_rgba8() } else { img.to_rgba8() };
        let th = crate::thumbhash::rgba_to_thumb_hash(tiny.width() as usize, tiny.height() as usize, tiny.as_raw()).map(|r| base64::Engine::encode(&base64::engine::general_purpose::STANDARD, r));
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
    fn resize_and_encode_webp(img: image::DynamicImage, max_dim: u32) -> Option<Vec<u8>> => {
        use std::io::Cursor;
        let (tw, th) = compute_thumbnail_dims(img.width(), img.height(), max_dim);
        let im = if tw < img.width() || th < img.height() {
            img.resize_exact(tw, th, image::imageops::FilterType::CatmullRom)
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
    pub(crate) async fn is_file_referenced(tx: &mut PgTx<'_>, fid: Uuid, ws: Uuid) -> Result<bool, sqlx::Error> => Ok(qso!(&mut **tx, "SELECT 1 WHERE EXISTS (SELECT 1 FROM users u WHERE u.avatar_file_id = $1) OR EXISTS (SELECT 1 FROM messages m JOIN channels c ON c.id = m.channel_id WHERE c.workspace_id = $2 AND m.deleted_at IS NULL AND (m.parent_id IS NULL OR EXISTS (SELECT 1 FROM messages pm WHERE pm.id = m.parent_id AND pm.deleted_at IS NULL)) AND (m.body -> 'attachments') @> jsonb_build_array(jsonb_build_object('file_id', $1::text)))", fid, ws)?.map(|_: i32| ()).is_some());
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
    pub(crate) async fn enqueue_deleted_storage_object(tx: &mut PgTx<'_>, f: &StoredFile) -> ApiResult<()> => { let l = &f.storage_location; qb!(sqlx::query("INSERT INTO deleted_storage_objects (id, file_id, object_key, storage_backend, storage_endpoint, storage_bucket) VALUES ($1, $2, $3, $4, $5, $6)"), Uuid::new_v4(), f.id, &f.object_key, &l.backend, &l.endpoint, &l.bucket).execute(&mut **tx).await.map(|_| ()).map_err(Into::into) };
    pub(crate) async fn enqueue_storage_object_cleanup(p: &PgPool, fid: Uuid, key: &str, l: &FileStorageLocation, delay: StdDuration) -> ApiResult<Uuid> => { let id = Uuid::new_v4(); qb!(sqlx::query("INSERT INTO deleted_storage_objects (id, file_id, object_key, storage_backend, storage_endpoint, storage_bucket, not_before) VALUES ($1, $2, $3, $4, $5, $6, now() + ($7::double precision * interval '1 second'))"), id, fid, key, &l.backend, &l.endpoint, &l.bucket, delay.as_secs_f64()).execute(p).await?; Ok(id) };
    async fn fail_deleted_obj(p: &PgPool, id: Uuid, err: &str) -> Result<(), sqlx::Error> => qx!(p, "UPDATE deleted_storage_objects SET attempts = attempts + 1, last_error = $2 WHERE id = $1 AND completed_at IS NULL", id, err.chars().take(500).collect::<String>()).map(|_| ());
    async fn claim_stale_upload_rows(p: &PgPool) -> Result<Vec<PgRow>, sqlx::Error> => qa!(p, "WITH expired AS (SELECT id, object_key, storage_backend, storage_endpoint, storage_bucket FROM files WHERE uploaded_at IS NULL AND ((upload_started_at IS NOT NULL AND upload_started_at <= now() - interval '5 minutes') OR (upload_started_at IS NULL AND upload_lease IS NOT NULL AND presign_expires_at <= now())) ORDER BY COALESCE(upload_started_at, presign_expires_at) ASC LIMIT 200 FOR UPDATE SKIP LOCKED) UPDATE files f SET upload_started_at = NULL, upload_lease = NULL, needs_upload_reconcile = false FROM expired e WHERE f.id = e.id RETURNING f.id, e.object_key, e.storage_backend, e.storage_endpoint, e.storage_bucket");
    async fn finish_stale_row(p: &PgPool, fid: Uuid, key: &str, ok: bool) -> Result<usize, sqlx::Error> => if ok { let _ = qx!(p, "DELETE FROM files WHERE id = $1 AND uploaded_at IS NULL AND upload_started_at IS NULL AND upload_lease IS NULL AND presign_expires_at <= now()", fid); Ok(1) } else { qx!(p, "UPDATE files SET upload_started_at = now() - interval '6 minutes', upload_lease = NULL WHERE id = $1 AND uploaded_at IS NULL AND upload_started_at IS NULL AND upload_lease IS NULL AND object_key = $2", fid, key).map(|_| 0) };
    async fn purge_expired_unclaimed_presigns(p: &PgPool) -> Result<usize, sqlx::Error> => Ok(qx!(p, "DELETE FROM files WHERE id IN (SELECT id FROM files WHERE uploaded_at IS NULL AND upload_started_at IS NULL AND upload_lease IS NULL AND presign_expires_at <= now() ORDER BY presign_expires_at ASC LIMIT 500 FOR UPDATE SKIP LOCKED)")?.rows_affected() as usize);
    async fn claim_stale_notebook_blob_rows(p: &PgPool) -> Result<Vec<PgRow>, sqlx::Error> => qa!(p, "WITH expired AS (SELECT id, object_key, storage_backend, storage_endpoint, storage_bucket FROM notebook_blobs WHERE uploaded_at IS NULL AND ((upload_started_at IS NOT NULL AND upload_started_at <= now() - interval '5 minutes') OR (upload_started_at IS NULL AND upload_lease IS NOT NULL AND presign_expires_at <= now())) ORDER BY COALESCE(upload_started_at, presign_expires_at) ASC LIMIT 200 FOR UPDATE SKIP LOCKED) UPDATE notebook_blobs b SET upload_started_at = NULL, upload_lease = NULL FROM expired e WHERE b.id = e.id RETURNING b.id, e.object_key, e.storage_backend, e.storage_endpoint, e.storage_bucket");
    async fn finish_stale_notebook_blob_row(p: &PgPool, bid: Uuid, key: &str, ok: bool) -> Result<usize, sqlx::Error> => if ok { let _ = qx!(p, "DELETE FROM notebook_blobs WHERE id = $1 AND uploaded_at IS NULL AND upload_started_at IS NULL AND upload_lease IS NULL AND presign_expires_at <= now()", bid); Ok(1) } else { qx!(p, "UPDATE notebook_blobs SET upload_started_at = now() - interval '6 minutes', upload_lease = NULL WHERE id = $1 AND uploaded_at IS NULL AND upload_started_at IS NULL AND upload_lease IS NULL AND object_key = $2", bid, key).map(|_| 0) };
    async fn purge_expired_unclaimed_notebook_blobs(p: &PgPool) -> Result<usize, sqlx::Error> => Ok(qx!(p, "DELETE FROM notebook_blobs WHERE id IN (SELECT id FROM notebook_blobs WHERE uploaded_at IS NULL AND upload_started_at IS NULL AND upload_lease IS NULL AND presign_expires_at <= now() ORDER BY presign_expires_at ASC LIMIT 500 FOR UPDATE SKIP LOCKED)")?.rows_affected() as usize);
    async fn purge_expired_notebook_tombstones(p: &PgPool) -> Result<usize, sqlx::Error> => Ok(qx!(p, "DELETE FROM notebook_note_tombstones WHERE id IN (SELECT id FROM notebook_note_tombstones WHERE created_at < now() - interval '90 days' ORDER BY created_at ASC LIMIT 1000 FOR UPDATE SKIP LOCKED)")?.rows_affected() as usize);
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
            let used: i64 = qs1!(&mut **tx, "SELECT ((SELECT COALESCE(SUM(obj_size), 0)::bigint FROM (SELECT MAX(size) AS obj_size FROM files WHERE workspace_id = $1 AND (uploaded_at IS NOT NULL OR presign_expires_at > now() OR (upload_started_at IS NOT NULL AND upload_started_at > now() - interval '15 minutes')) GROUP BY object_key, COALESCE(storage_backend, ''), COALESCE(storage_endpoint, ''), COALESCE(storage_bucket, '')) dedup_files) + (SELECT COALESCE(SUM(size_bytes), 0)::bigint FROM notebook_blobs WHERE workspace_id = $1 AND (uploaded_at IS NOT NULL OR presign_expires_at > now())) + (SELECT COALESCE(SUM(content_size_bytes), 0)::bigint FROM notebook_notes WHERE workspace_id = $1))::bigint", ws)?;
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
        let is_guest = role == "guest";
        let candidates = if is_guest {
            qb!(
                sqlx::query("SELECT f.id, f.object_key, f.mime FROM files f WHERE f.workspace_id = $1 AND f.checksum = $2 AND f.size = $3 AND f.purpose = $4 AND f.uploaded_at IS NOT NULL AND f.storage_backend IS NOT DISTINCT FROM $5 AND f.storage_endpoint IS NOT DISTINCT FROM $6 AND f.storage_bucket IS NOT DISTINCT FROM $7 AND (f.uploader_id = $8 OR EXISTS (SELECT 1 FROM messages m JOIN channels c ON c.id = m.channel_id JOIN channel_members cm ON cm.channel_id = m.channel_id AND cm.user_id = $8 WHERE c.workspace_id = f.workspace_id AND m.deleted_at IS NULL AND m.seq > cm.cleared_before_seq AND (m.parent_id IS NULL OR EXISTS (SELECT 1 FROM messages pm WHERE pm.id = m.parent_id AND pm.deleted_at IS NULL AND pm.seq > cm.cleared_before_seq)) AND (m.body -> 'attachments') @> jsonb_build_array(jsonb_build_object('file_id', f.id::text)))) ORDER BY (f.thumbhash IS NOT NULL) DESC, (f.image_width IS NOT NULL) DESC, f.uploaded_at DESC LIMIT 5"),
                ws, cs, sz, purp, &loc.backend, &loc.endpoint, &loc.bucket, uid
            )
            .fetch_all(pool)
            .await?
        } else {
            qb!(
                sqlx::query("SELECT f.id, f.object_key, f.mime FROM files f WHERE f.workspace_id = $1 AND f.checksum = $2 AND f.size = $3 AND f.purpose = $4 AND f.uploaded_at IS NOT NULL AND f.storage_backend IS NOT DISTINCT FROM $5 AND f.storage_endpoint IS NOT DISTINCT FROM $6 AND f.storage_bucket IS NOT DISTINCT FROM $7 ORDER BY (f.thumbhash IS NOT NULL) DESC, (f.image_width IS NOT NULL) DESC, f.uploaded_at DESC LIMIT 5"),
                ws, cs, sz, purp, &loc.backend, &loc.endpoint, &loc.bucket
            )
            .fetch_all(pool)
            .await?
        };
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
            if !storage.exists(&cand_key).await.unwrap_or(false) {
                continue;
            }
            let family_matches = target_family.is_some()
                && media_thumbnail_family(&cand_mime) == target_family;
            let has_thumbnail = if family_matches {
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
            let Some(live_cand) = qb!(
                sqlx::query("SELECT mime, image_width, image_height, thumbhash FROM files WHERE id = $1 AND workspace_id = $2 AND object_key = $3 AND checksum = $4 AND size = $5 AND purpose = $6 AND uploaded_at IS NOT NULL AND storage_backend IS NOT DISTINCT FROM $7 AND storage_endpoint IS NOT DISTINCT FROM $8 AND storage_bucket IS NOT DISTINCT FROM $9 FOR SHARE"),
                cand_id, ws, &cand_key, cs, sz, purp, &loc.backend, &loc.endpoint, &loc.bucket
            )
            .fetch_optional(&mut *tx)
            .await? else {
                let _ = tx.rollback().await;
                continue;
            };
            let live_mime: String = live_cand.get("mime");
            let live_family_ok = target_family.is_some()
                && media_thumbnail_family(&live_mime) == target_family;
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
    async fn insert_file_tx(tx: &mut PgTx<'_>, ids: (Uuid, Uuid, i64), txt: (&str, &str, &str), exp: UtcDt, loc: &FileStorageLocation, purp: &str) -> ApiResult<StoredFile> => {
        let (id, (ws, uid, sz), (n, m, cs)) = (Uuid::new_v4(), ids, txt);
        let sql = format!("INSERT INTO files (id, workspace_id, uploader_id, object_key, name, mime, size, checksum, presign_expires_at, storage_backend, storage_endpoint, storage_bucket, purpose) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13) RETURNING {FILE_COLS}");
        Ok(file_from_row(&qb!(sqlx::query(sqlx::AssertSqlSafe(sql)), id, ws, uid, id.to_string(), n.trim(), m, sz, cs, exp, &loc.backend, &loc.endpoint, &loc.bucket, purp).fetch_one(&mut **tx).await?))
    };
    #[allow(clippy::too_many_arguments)]
    pub async fn create_file_with_quota(pool: &PgPool, ws: Uuid, uid: Uuid, name: &str, mime: &str, sz: i64, cs: &str, plans: &PlansDomainConfig, gmax: i64, max_av: i64, pack_gb: i64, blocked: &[String], ttl_min: i64, loc: &FileStorageLocation, purpose: &str) -> ApiResult<StoredFile> => {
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
        let f = insert_file_tx(&mut tx, (ws, uid, sz), (name, &nm, cs), Utc::now() + Duration::minutes(ttl_min.clamp(1, 180)), loc, purp).await?;
        tx.commit().await?;
        Ok(f)
    };
    pub async fn create_file(p: &PgPool, ws: Uuid, uid: Uuid, n: &str, m: &str, sz: i64, cs: &str) -> ApiResult<StoredFile> => {
        let mut tx = p.begin().await?;
        lock_workspace_memberships(&mut tx, ws, &[uid]).await?;
        crate::billing::ensure_workspace_writable_in_tx(&mut tx, ws).await?;
        validate_file_metadata(n, m, sz)?;
        let f = insert_file_tx(&mut tx, (ws, uid, sz), (n, &normalize_mime(m, n)?, cs), presign_expiry(), &FileStorageLocation::default(), FILE_PURPOSE_ATTACHMENT).await?;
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
        let Some((prev_k, prev_l, sz)): Option<(String, Option<Uuid>, i64)> = sqlx::query_as("SELECT object_key, upload_lease, size FROM files WHERE id = $1 AND uploader_id = $2 AND uploaded_at IS NULL FOR UPDATE").bind(fid).bind(uid).fetch_optional(&mut *tx).await? else { let _ = tx.rollback().await; return Err(lease_lost_err()); };
        let (exp, lease) = (Utc::now() + Duration::seconds(direct_upload_window_secs(sz, ttl_min.clamp(1, 180) * 60)), Uuid::new_v4());
        let Some(row) = qo!(&mut *tx, sqlx::AssertSqlSafe(format!("UPDATE files SET upload_lease = $3, object_key = $4, presign_expires_at = GREATEST(presign_expires_at, $5) WHERE id = $1 AND uploader_id = $2 AND uploaded_at IS NULL AND upload_started_at IS NULL AND presign_expires_at > now() RETURNING {FILE_COLS}")), fid, uid, lease, format!("{fid}-{lease}"), exp)? else { let _ = tx.rollback().await; return Err(lease_lost_err()); };
        tx.commit().await?;
        let mut f = file_from_row(&row);
        if prev_k != f.object_key && (prev_l.is_some() || prev_k != fid.to_string()) { f.superseded_object_key = Some(prev_k); }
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
        let prev: Option<String> = qso!(&mut *tx, "SELECT object_key FROM files WHERE id = $1 AND uploader_id = $2 AND uploaded_at IS NULL", fid, uid)?;
        let lease = Uuid::new_v4();
        let Some(row) = qo!(&mut *tx, sqlx::AssertSqlSafe(format!("UPDATE files SET upload_started_at = now(), upload_lease = $3, object_key = $4, needs_upload_reconcile = false WHERE id = $1 AND uploader_id = $2 AND uploaded_at IS NULL AND presign_expires_at > now() AND (upload_started_at IS NULL OR upload_started_at < now() - interval '5 minutes') RETURNING {FILE_COLS}")), fid, uid, lease, format!("{fid}-{lease}"))? else { let _ = tx.rollback().await; return Err(claim_upload_error(p, fid, uid).await); };
        tx.commit().await?;
        let mut f = file_from_row(&row);
        f.superseded_object_key = prev.filter(|k| k != &f.object_key);
        Ok(f)
    };
    async fn claim_upload_error(p: &PgPool, fid: Uuid, uid: Uuid) -> ApiError => {
        let f = match qo!(p, sqlx::AssertSqlSafe(format!("SELECT {FILE_COLS} FROM files WHERE id = $1")), fid) { Ok(Some(r)) => file_from_row(&r), Ok(None) => return ApiError::NotFound, Err(e) => return ApiError::Internal(e.into()) };
        if f.uploader_id != uid { return ApiError::Forbidden; }
        if let Err(e) = ensure_workspace_member(p, f.workspace_id, uid).await { return e; }
        if f.uploaded_at.is_some() { bad_err("file_already_uploaded", "文件已经上传") } else if f.presign_expires_at <= Utc::now() { bad_err("upload_expired", "上传链接已过期，请重新选择文件") } else { bad_err("upload_in_progress", "文件正在上传") }
    };
    pub async fn file_for_download(p: &PgPool, fid: Uuid, uid: Uuid) -> ApiResult<StoredFile> => {
        let row = qo!(p, "SELECT f.id, f.workspace_id, f.uploader_id, f.object_key, f.name, f.mime, f.size, f.checksum, f.uploaded_at, f.presign_expires_at, f.upload_started_at, f.upload_lease, f.storage_backend, f.storage_endpoint, f.storage_bucket, (fw.suspended_at IS NULL AND ((EXISTS (SELECT 1 FROM memberships wm WHERE wm.workspace_id = f.workspace_id AND wm.user_id = $2 AND wm.deactivated_at IS NULL) AND ((f.uploader_id = $2 AND NOT EXISTS (SELECT 1 FROM messages m_clr JOIN channel_members cm_clr ON cm_clr.channel_id = m_clr.channel_id AND cm_clr.user_id = $2 WHERE m_clr.deleted_at IS NULL AND (m_clr.seq <= cm_clr.cleared_before_seq OR (m_clr.parent_id IS NOT NULL AND EXISTS (SELECT 1 FROM messages pm_clr WHERE pm_clr.id = m_clr.parent_id AND pm_clr.deleted_at IS NULL AND pm_clr.seq <= cm_clr.cleared_before_seq))) AND (m_clr.body -> 'attachments') @> jsonb_build_array(jsonb_build_object('file_id', $1::text)))) OR EXISTS (SELECT 1 FROM messages m JOIN channels c ON c.id = m.channel_id JOIN channel_members cm ON cm.channel_id = m.channel_id AND cm.user_id = $2 WHERE c.workspace_id = f.workspace_id AND m.deleted_at IS NULL AND m.seq > cm.cleared_before_seq AND (m.parent_id IS NULL OR EXISTS (SELECT 1 FROM messages pm WHERE pm.id = m.parent_id AND pm.deleted_at IS NULL AND pm.seq > cm.cleared_before_seq)) AND (m.body -> 'attachments') @> jsonb_build_array(jsonb_build_object('file_id', $1::text))))) OR EXISTS (SELECT 1 FROM users u JOIN memberships wm ON wm.user_id = u.id AND wm.workspace_id = f.workspace_id WHERE u.avatar_file_id = f.id AND u.deactivated_at IS NULL AND wm.deactivated_at IS NULL AND (u.id = $2 OR EXISTS (SELECT 1 FROM memberships m_owner JOIN memberships m_viewer ON m_viewer.workspace_id = m_owner.workspace_id JOIN workspaces sw ON sw.id = m_owner.workspace_id WHERE m_owner.user_id = u.id AND m_owner.deactivated_at IS NULL AND m_viewer.user_id = $2 AND m_viewer.deactivated_at IS NULL AND sw.suspended_at IS NULL AND (m_viewer.role <> 'guest' OR EXISTS (SELECT 1 FROM channel_members cm_g JOIN channel_members cm_o ON cm_o.channel_id = cm_g.channel_id JOIN channels c_g ON c_g.id = cm_g.channel_id WHERE c_g.workspace_id = m_viewer.workspace_id AND cm_g.user_id = $2 AND cm_o.user_id = u.id))))))) AS allowed FROM files f JOIN workspaces fw ON fw.id = f.workspace_id WHERE f.id = $1", fid, uid)?.ok_or(ApiError::NotFound)?;
        err_if! { !row.get::<bool, _>("allowed") => ApiError::Forbidden; }
        let f = file_from_row(&row);
        f.uploaded_at.map(|_| f).ok_or(ApiError::NotFound)
    };
    pub async fn file_for_thumbnail_upload(p: &PgPool, fid: Uuid, uid: Uuid) -> ApiResult<StoredFile> => {
        let row = qo!(p, sqlx::AssertSqlSafe(format!("SELECT {FILE_COLS} FROM files WHERE id = $1")), fid)?.ok_or(ApiError::NotFound)?;
        let f = file_from_row(&row);
        err_if! { f.uploader_id != uid => ApiError::Forbidden; }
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
        let (ws, uploader): (Uuid, Uuid) = sqlx::query_as("SELECT workspace_id, uploader_id FROM files WHERE id = $1").bind(fid).fetch_optional(&mut **tx).await?.ok_or(ApiError::NotFound)?;
        err_if! { uploader != uid => ApiError::Forbidden; }
        lock_workspace_memberships(tx, ws, &[uid]).await?;
        let f = file_from_row(&qo!(&mut **tx, sqlx::AssertSqlSafe(format!("SELECT {FILE_COLS} FROM files WHERE id = $1 AND workspace_id = $2 FOR SHARE")), fid, ws)?.ok_or(ApiError::NotFound)?);
        err_if! { f.uploader_id != uid => ApiError::Forbidden; }
        validate_avatar_metadata_with_max(&f.mime, f.size, f.uploaded_at.is_some(), max_b)?;
        Ok(f)
    };
    #[allow(clippy::too_many_arguments)]
    pub async fn finish_upload_with_image_meta(p: &PgPool, fid: Uuid, uid: Uuid, lease: Uuid, sz: i64, cs: &str, meta: Option<&ImageMetadata>) -> ApiResult<()> => {
        let mut tx = p.begin().await?;
        let Some(ws): Option<Uuid> = qso!(&mut *tx, "SELECT workspace_id FROM files WHERE id = $1 AND upload_lease = $2 AND uploaded_at IS NULL", fid, lease)? else { let _ = tx.rollback().await; return Err(lease_lost_err()); };
        lock_workspace_memberships(&mut tx, ws, &[uid]).await?;
        crate::billing::ensure_workspace_writable_in_tx(&mut tx, ws).await?;
        let (iw, ih, th) = meta.filter(|m| m.width > 0 && m.height > 0).map_or((None, None, None), |m| (Some(m.width), Some(m.height), m.thumbhash.as_deref().filter(|v| !v.is_empty())));
        if qb!(sqlx::query("UPDATE files SET size = $3, checksum = $4, uploaded_at = now(), upload_started_at = NULL, upload_lease = NULL, image_width = $5, image_height = $6, thumbhash = $7 WHERE id = $1 AND upload_lease = $2 AND uploaded_at IS NULL RETURNING 1"), fid, lease, sz, cs, iw, ih, th).fetch_optional(&mut *tx).await?.is_none() {
            let _ = tx.rollback().await;
            return Err(lease_lost_err());
        }
        tx.commit().await.map_err(Into::into)
    };
    pub async fn delete_file(p: &PgPool, fid: Uuid, uid: Uuid) -> ApiResult<StoredFile> => {
        let pre = file_for_download(p, fid, uid).await?;
        let mut tx = p.begin().await?;
        lock_workspace_memberships(&mut tx, pre.workspace_id, &[uid]).await?;
        crate::billing::ensure_workspace_writable_in_tx(&mut tx, pre.workspace_id).await?;
        let f = file_from_row(&qo!(&mut *tx, sqlx::AssertSqlSafe(format!("SELECT {FILE_COLS} FROM files WHERE id = $1 AND workspace_id = $2 FOR UPDATE")), fid, pre.workspace_id)?.ok_or(ApiError::NotFound)?);
        let role: String = qso!(&mut *tx, "SELECT role FROM memberships WHERE workspace_id = $1 AND user_id = $2 AND deactivated_at IS NULL", f.workspace_id, uid)?.ok_or(ApiError::Forbidden)?;
        err_if! {
            f.uploader_id != uid && !matches!(role.as_str(), "owner" | "admin") => ApiError::Forbidden;
            is_file_referenced(&mut tx, fid, f.workspace_id).await? => ApiError::conflict("file_referenced", "文件仍被消息或头像引用，无法删除");
        }
        del_and_enqueue_tx(&mut tx, &f).await?;
        tx.commit().await?;
        Ok(f)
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
        for row in qa!(&mut *tx, "SELECT f.id, f.workspace_id, f.uploader_id, f.object_key, f.name, f.mime, f.size, f.checksum, f.uploaded_at, f.presign_expires_at, f.upload_started_at, f.upload_lease, f.storage_backend, f.storage_endpoint, f.storage_bucket FROM files f WHERE f.purpose = 'avatar' AND f.uploaded_at IS NOT NULL AND f.uploaded_at <= now() - ($1::bigint * interval '1 second') AND NOT EXISTS (SELECT 1 FROM users u WHERE u.avatar_file_id = f.id) AND NOT EXISTS (SELECT 1 FROM messages m JOIN channels c ON c.id = m.channel_id WHERE c.workspace_id = f.workspace_id AND m.deleted_at IS NULL AND (m.parent_id IS NULL OR EXISTS (SELECT 1 FROM messages pm WHERE pm.id = m.parent_id AND pm.deleted_at IS NULL)) AND (m.body -> 'attachments') @> jsonb_build_array(jsonb_build_object('file_id', f.id::text))) ORDER BY f.uploaded_at ASC LIMIT 64 FOR UPDATE OF f SKIP LOCKED", grace.as_secs().min(i64::MAX as u64) as i64)? {
            let f = file_from_row(&row);
            if !is_file_referenced(&mut tx, f.id, f.workspace_id).await? { del_and_enqueue_tx(&mut tx, &f).await?; n += 1; }
        }
        tx.commit().await?;
        Ok(n)
    };
    pub async fn flush_deleted_storage_objects(state: &AppState, batch: i64) -> Res<usize> => {
        let mut n = 0;
        for r in qa!(&state.db, "SELECT id, object_key, storage_backend, storage_endpoint, storage_bucket FROM deleted_storage_objects WHERE completed_at IS NULL AND not_before <= now() ORDER BY attempts ASC, created_at ASC LIMIT $1", batch.clamp(1, 256))? {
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
            let Some(st) = state.try_storage_for_location(&loc) else { fail_deleted_obj(&state.db, oid, "storage_target_unavailable").await?; continue; };
            let res = if is_thumb_only {
                st.delete(&key).await
            } else {
                match st.delete(&key).await { Ok(()) => st.delete(&thumbnail_object_key(&key)).await, Err(e) => Err(e) }
            };
            match res {
                Ok(()) => { qx!(&state.db, "UPDATE deleted_storage_objects SET completed_at = now() WHERE id = $1", oid)?; n += 1; }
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
        let sql = format!("SELECT f.id, f.name, f.mime, f.size, f.created_at, f.uploader_id, u.display_name AS uploader_name, u.avatar_file_id AS uploader_avatar_file_id, src.channel_id, src.channel_kind, src.channel_name, src.message_id, src.parent_id, f.image_width, f.image_height, f.thumbhash FROM files f JOIN users u ON u.id = f.uploader_id JOIN memberships wm ON wm.workspace_id = f.workspace_id AND wm.user_id = $2 LEFT JOIN LATERAL (SELECT c.id AS channel_id, c.kind AS channel_kind, {} AS channel_name, m.id AS message_id, m.parent_id AS parent_id FROM messages m JOIN channels c ON c.id = m.channel_id JOIN channel_members cm ON cm.channel_id = m.channel_id AND cm.user_id = $2 WHERE m.deleted_at IS NULL AND m.seq > cm.cleared_before_seq AND (m.parent_id IS NULL OR EXISTS (SELECT 1 FROM messages pm WHERE pm.id = m.parent_id AND pm.deleted_at IS NULL AND pm.seq > cm.cleared_before_seq)) AND c.workspace_id = f.workspace_id AND ($3::uuid IS NULL OR m.channel_id = $3) AND (m.body -> 'attachments') @> jsonb_build_array(jsonb_build_object('file_id', f.id::text)) ORDER BY m.created_at DESC LIMIT 1) src ON true WHERE f.workspace_id = $1 AND wm.deactivated_at IS NULL AND f.uploaded_at IS NOT NULL AND (src.channel_id IS NOT NULL OR (f.uploader_id = $2 AND f.purpose <> 'avatar' AND NOT EXISTS (SELECT 1 FROM users av WHERE av.avatar_file_id = f.id) AND NOT EXISTS (SELECT 1 FROM messages m_clr JOIN channel_members cm_clr ON cm_clr.channel_id = m_clr.channel_id AND cm_clr.user_id = $2 WHERE m_clr.deleted_at IS NULL AND (m_clr.seq <= cm_clr.cleared_before_seq OR (m_clr.parent_id IS NOT NULL AND EXISTS (SELECT 1 FROM messages pm_clr WHERE pm_clr.id = m_clr.parent_id AND pm_clr.deleted_at IS NULL AND pm_clr.seq <= cm_clr.cleared_before_seq))) AND (m_clr.body -> 'attachments') @> jsonb_build_array(jsonb_build_object('file_id', f.id::text))))) AND ($3::uuid IS NULL OR src.channel_id = $3) AND ($4::uuid IS NULL OR f.uploader_id = $4) AND ($5::text IS NULL OR f.name ILIKE $5 ESCAPE '\\') AND ($8::timestamptz IS NULL OR $9::uuid IS NULL OR (f.created_at, f.id) < ($8::timestamptz, $9::uuid)) ORDER BY f.created_at DESC, f.id DESC LIMIT $6 OFFSET $7", channel_display_name_sql("c", "$2"));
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
}
