//! Pure Rust native Photos, Videos & Camera bridge for iOS and Android.
//!
//! - **iOS**:
//!   - Combined Photos & Videos library picker via `PHPickerViewController` (zero Photo Library
//!     permission, synced Light/Dark `overrideUserInterfaceStyle`, ordered 1-2-3 selection, live
//!     `NSProgress` reporting during iCloud downloads & video transcoding, and disk-backed staging).
//!   - Native camera capture via `UIImagePickerController` (`sourceType = .camera`, photos & videos)
//!     with `AVCaptureDevice` authorization checks and `app-settings:` deep-link support.
//!   - Hardware standard-quality compression via `ImageIO` (`CGImageSourceCreateThumbnailAtIndex`)
//!     for photos and `AVAssetExportSession` (1080p/720p H.264 MP4) for videos.
//! - **Android**:
//!   - Zero-permission System Photo Picker via `MediaStore.ACTION_PICK_IMAGES` (API 33+ and API 30+
//!     R-Ext2) with BOTH photos and videos enabled (omitting `image/*`-only filter) plus ordered
//!     selection; graceful `ACTION_GET_CONTENT` (`image/*` + `video/*`) fallback on API 26–29.
//!   - Native camera capture via `MediaStore.ACTION_IMAGE_CAPTURE` / `ACTION_VIDEO_CAPTURE` backed
//!     by `nsh::activity::output_file` (`FilesProvider`, zero `CAMERA` runtime permission required).
//!   - Hardware EXIF-aware image compression via `nsh::picker::prepare_image` (2048px JPEG).

use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NativeCameraMode {
    Photo,
    Video,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NativeMediaPickerOptions {
    pub limit: u32,
    pub max_bytes: u64,
    /// Keeps native iOS picker chrome synchronized with OarChat's theme
    /// (`Some(true)` = Dark, `Some(false)` = Light, `None` = Follow System).
    pub is_dark: Option<bool>,
    /// When `true`, picked items are streamed into private cache files on disk
    /// (`NativePickedMedia::StagedFile`) instead of loading whole batches into RAM.
    pub stage_to_disk: bool,
    /// When `true`, restrict the native picker to images only (e.g., avatar uploads).
    pub images_only: bool,
}

impl Default for NativeMediaPickerOptions {
    fn default() -> Self {
        Self {
            limit: 10,
            max_bytes: 100 * 1024 * 1024,
            is_dark: None,
            stage_to_disk: true,
            images_only: false,
        }
    }
}

#[derive(Debug, Clone)]
pub struct NativeMediaProgress {
    pub completed: usize,
    pub total: usize,
    pub current_name: String,
    pub fraction: f32,
}

#[derive(Debug, Clone)]
pub enum NativePickedMedia {
    /// Legacy in-memory payload (kept for compatibility & unit tests).
    Read {
        name: String,
        mime: String,
        bytes: Vec<u8>,
    },
    /// Disk-backed staged file inside private cache directory (`oarchat-media-staging`).
    /// Caller cleans up with [`cleanup_staging_file`] once uploaded or discarded.
    StagedFile {
        path: PathBuf,
        name: String,
        mime: String,
        size_bytes: u64,
        is_video: bool,
        width: Option<u32>,
        height: Option<u32>,
        duration_secs: Option<f64>,
    },
    TooLarge {
        name: String,
        size: u64,
    },
    /// Explicit per-item failure (e.g. iCloud download failure or unreadable URI) so callers
    /// surface a clear error instead of misreporting a 0-byte empty file.
    Failed {
        name: String,
        reason: String,
    },
}

#[derive(Debug, Clone)]
pub enum NativeCameraOutcome {
    Captured(NativePickedMedia),
    Cancelled,
    PermissionDenied,
    Unavailable(String),
}

/// Returns `true` on mobile platforms that provide a dedicated native Photos + Videos picker
/// (`PHPickerViewController` on iOS, `MediaStore.ACTION_PICK_IMAGES` on Android).
pub const fn is_native_media_picker_supported() -> bool {
    cfg!(any(target_os = "ios", target_os = "android"))
}

/// Returns `true` on mobile platforms that support native camera photo/video capture.
pub const fn is_native_camera_supported() -> bool {
    cfg!(any(target_os = "ios", target_os = "android"))
}

/// Returns `true` when the platform requires choosing Photo vs Video before invoking the
/// system camera (Android uses separate `ACTION_IMAGE_CAPTURE` and `ACTION_VIDEO_CAPTURE` intents,
/// whereas iOS `UIImagePickerController` exposes a native Photo/Video mode switcher in-camera).
pub const fn native_camera_requires_mode_choice() -> bool {
    cfg!(target_os = "android")
}

/// Presents a native combined Photos & Videos picker when supported by the platform
/// (iOS via `PHPickerViewController`, Android via `MediaStore.ACTION_PICK_IMAGES`).
///
/// Calls `on_done(Some(items))` when the native picker ran (empty vec if cancelled),
/// or `on_done(None)` when the platform does not provide this picker and the caller
/// should fall back to `nsh_core::prelude::pick_files`.
pub fn pick_native_media<F>(limit: u32, max_bytes: u64, on_done: F)
where
    F: FnOnce(Option<Vec<NativePickedMedia>>) + Send + 'static,
{
    pick_native_media_with_progress(
        NativeMediaPickerOptions {
            limit,
            max_bytes,
            is_dark: None,
            stage_to_disk: false,
            images_only: false,
        },
        |_| {},
        on_done,
    );
}

/// Presents the native combined Photos & Videos picker with theme synchronization,
/// optional disk-backed staging, and live loading/transcoding progress callbacks.
pub fn pick_native_media_with_progress<FP, FD>(
    options: NativeMediaPickerOptions,
    on_progress: FP,
    on_done: FD,
) where
    FP: Fn(NativeMediaProgress) + Send + Sync + 'static,
    FD: FnOnce(Option<Vec<NativePickedMedia>>) + Send + 'static,
{
    #[cfg(target_os = "ios")]
    {
        let mut opts = options;
        opts.limit = opts.limit.clamp(1, 100);
        let prog: std::sync::Arc<dyn Fn(NativeMediaProgress) + Send + Sync> =
            std::sync::Arc::new(on_progress);
        let cb =
            std::sync::Arc::new(std::sync::Mutex::new(Some(Box::new(on_done)
                as Box<dyn FnOnce(Option<Vec<NativePickedMedia>>) + Send + 'static>)));
        dispatch2::DispatchQueue::main().exec_async(move || {
            ios_picker::present_photos_and_videos_picker(opts, prog, cb);
        });
    }
    #[cfg(target_os = "android")]
    {
        let mut opts = options;
        opts.limit = opts.limit.clamp(1, 100);
        let prog: std::sync::Arc<dyn Fn(NativeMediaProgress) + Send + Sync> =
            std::sync::Arc::new(on_progress);
        let done = std::sync::Arc::new(std::sync::Mutex::new(Some(on_done)));
        let done_bg = std::sync::Arc::clone(&done);
        if std::thread::Builder::new()
            .name("oarchat-android-picker".into())
            .spawn(move || {
                let res = android_picker::pick_photos_and_videos(opts, prog);
                if let Some(cb) = done_bg.lock().unwrap_or_else(|e| e.into_inner()).take() {
                    cb(res);
                }
            })
            .is_err()
            && let Some(cb) = done.lock().unwrap_or_else(|e| e.into_inner()).take()
        {
            cb(None);
        }
    }
    #[cfg(not(any(target_os = "ios", target_os = "android")))]
    {
        let _ = (options, on_progress);
        on_done(None);
    }
}

/// Launches the platform-native camera to capture a photo or record a video directly into
/// a private staging file.
pub fn capture_native_camera<F>(
    mode: NativeCameraMode,
    max_bytes: u64,
    is_dark: Option<bool>,
    on_done: F,
) where
    F: FnOnce(NativeCameraOutcome) + Send + 'static,
{
    #[cfg(target_os = "ios")]
    {
        let cb = std::sync::Arc::new(std::sync::Mutex::new(Some(
            Box::new(on_done) as Box<dyn FnOnce(NativeCameraOutcome) + Send + 'static>
        )));
        dispatch2::DispatchQueue::main().exec_async(move || {
            ios_picker::present_camera_picker(mode, max_bytes, is_dark, cb);
        });
    }
    #[cfg(target_os = "android")]
    {
        let _ = is_dark;
        let done = std::sync::Arc::new(std::sync::Mutex::new(Some(on_done)));
        let done_bg = std::sync::Arc::clone(&done);
        if std::thread::Builder::new()
            .name("oarchat-android-camera".into())
            .spawn(move || {
                let outcome = android_picker::capture_camera(mode, max_bytes);
                if let Some(cb) = done_bg.lock().unwrap_or_else(|e| e.into_inner()).take() {
                    cb(outcome);
                }
            })
            .is_err()
            && let Some(cb) = done.lock().unwrap_or_else(|e| e.into_inner()).take()
        {
            cb(NativeCameraOutcome::Unavailable(
                "failed to spawn camera worker thread".into(),
            ));
        }
    }
    #[cfg(not(any(target_os = "ios", target_os = "android")))]
    {
        let _ = (mode, max_bytes, is_dark);
        on_done(NativeCameraOutcome::Unavailable(
            "native camera capture is only available on iOS and Android".into(),
        ));
    }
}

/// Coordinates parallel payload preparation (e.g., `PHPicker` item-provider loading or
/// camera JPEG encoding) with UIKit's animated `dismissViewControllerAnimated:YES` so
/// `on_done` fires ONLY after **both** work and UIKit dismissal have completed — zero
/// latency overhead while guaranteeing `NativePickerGuard` never releases mid-dismissal.
#[cfg_attr(not(target_os = "ios"), allow(dead_code))]
pub(crate) struct DismissalResultGate<T> {
    dismissed: bool,
    result: Option<T>,
}

#[cfg_attr(not(target_os = "ios"), allow(dead_code))]
impl<T> DismissalResultGate<T> {
    pub(crate) const fn new() -> Self {
        Self {
            dismissed: false,
            result: None,
        }
    }

    pub(crate) fn mark_dismissed(&mut self) -> Option<T> {
        self.dismissed = true;
        self.result.take()
    }

    pub(crate) fn set_result(&mut self, value: T) -> Option<T> {
        if self.dismissed {
            Some(value)
        } else {
            self.result = Some(value);
            None
        }
    }
}

static EXTERNAL_PICKER_IN_FLIGHT: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

/// RAII slot held while an external OS file picker (`nsh_core::prelude::pick_files`) is
/// active on iOS so `oarchat-nshm` sheets (`PHPicker`, Camera, Share, Export, `ASWebAuth`)
/// and `nsh-platform-ios`'s `UIDocumentPickerViewController` are mutually exclusive.
pub struct IosExternalPickerSlot {
    armed: bool,
}

impl Drop for IosExternalPickerSlot {
    fn drop(&mut self) {
        if self.armed {
            EXTERNAL_PICKER_IN_FLIGHT.store(false, std::sync::atomic::Ordering::Release);
        }
    }
}

/// Acquires the cross-picker single-flight slot before launching `nsh_core::prelude::pick_files`
/// on iOS, waiting until `rootViewController` has no active modal sheet or navigation transition
/// (up to `4 × 200ms`). Returns `None` if UIKit remains busy so callers never present into an
/// active transition or wedge `native_picker_in_flight`. No-op on non-iOS platforms.
pub fn acquire_ios_external_picker_slot<F>(on_done: F)
where
    F: FnOnce(Option<IosExternalPickerSlot>) + Send + 'static,
{
    #[cfg(target_os = "ios")]
    {
        let cb =
            std::sync::Arc::new(std::sync::Mutex::new(Some(Box::new(on_done)
                as Box<dyn FnOnce(Option<IosExternalPickerSlot>) + Send + 'static>)));
        dispatch2::DispatchQueue::main().exec_async(move || {
            ios_picker::acquire_external_picker_slot_on_main(4, cb);
        });
    }
    #[cfg(not(target_os = "ios"))]
    {
        on_done(Some(IosExternalPickerSlot { armed: false }));
    }
}

/// Waits on the iOS main queue until any active `presentedViewController` dismissal animation
/// completes (up to ~1.2s) before releasing `IosExternalPickerSlot` and `NativePickerGuard`.
/// No-op on non-iOS platforms.
pub fn wait_for_ios_presentation_settled<F>(on_done: F)
where
    F: FnOnce() + Send + 'static,
{
    #[cfg(target_os = "ios")]
    {
        let cb = std::sync::Arc::new(std::sync::Mutex::new(Some(
            Box::new(on_done) as Box<dyn FnOnce() + Send + 'static>
        )));
        dispatch2::DispatchQueue::main().exec_async(move || {
            crate::share::ios_impl::wait_until_presentation_settled_on_main(10, cb);
        });
    }
    #[cfg(not(target_os = "ios"))]
    {
        on_done();
    }
}

#[cfg(target_os = "ios")]
pub(crate) fn clear_stale_ios_picker_state_on_main() {
    EXTERNAL_PICKER_IN_FLIGHT.store(false, std::sync::atomic::Ordering::Release);
    ios_picker::clear_stale_picker_state_on_main();
}

#[cfg(target_os = "ios")]
pub(crate) fn is_ios_picker_lock_held() -> bool {
    ios_picker::is_picker_lock_held()
        || EXTERNAL_PICKER_IN_FLIGHT.load(std::sync::atomic::Ordering::Acquire)
}

/// Opens the app's system settings page on iOS (`app-settings:`) so users who previously
/// denied Camera access can re-enable it cleanly. Returns `true` if dispatched.
pub fn open_app_permission_settings() -> bool {
    #[cfg(target_os = "ios")]
    {
        ios_picker::open_ios_settings();
        true
    }
    #[cfg(not(target_os = "ios"))]
    {
        false
    }
}

/// Compresses a staged local media file for Standard (data-saving) upload off the UI thread.
///
/// Compresses a staged local media file for Standard (data-saving) upload off the UI thread.
///
/// - **Photos**: Single-pass hardware-accelerated EXIF-aware downscale to `<= max_dim`,
///   optional clockwise 90° `rotation_quarter_turns` (`0..=3`), and JPEG encoding at
///   `jpeg_quality` (0.0..=1.0), converting HEIC/HEIF to cross-platform JPEG. Skips animated
///   GIFs so animations remain intact.
/// - **Videos**: Hardware 1080p/720p H.264 MP4 export on iOS (`AVAssetExportSession`) when
///   large or QuickTime `.mov`; returns `None` when compression is unnecessary or unavailable,
///   in which case the caller uploads the original file as-is.
pub fn compress_staged_media_standard(
    path: &Path,
    name: &str,
    mime: &str,
    is_video: bool,
    max_dim: u32,
    jpeg_quality: f32,
    rotation_quarter_turns: u8,
) -> Option<(String, String, Vec<u8>)> {
    #[cfg(not(target_arch = "wasm32"))]
    {
        if !path.is_file() {
            return None;
        }
        let mime_low = mime.trim().to_ascii_lowercase();
        if !is_video && (mime_low == "image/gif" || name.to_ascii_lowercase().ends_with(".gif")) {
            return None;
        }
        let turns = if is_video {
            0
        } else {
            rotation_quarter_turns % 4
        };
        #[cfg(target_os = "ios")]
        {
            if is_video {
                return ios_picker::compress_video_mp4(path, name);
            }
            return apple_image_codec::compress_image_path_jpeg(
                path,
                name,
                max_dim,
                jpeg_quality,
                turns,
            );
        }
        #[cfg(target_os = "macos")]
        {
            if is_video {
                return None;
            }
            return apple_image_codec::compress_image_path_jpeg(
                path,
                name,
                max_dim,
                jpeg_quality,
                turns,
            );
        }
        #[cfg(target_os = "android")]
        {
            if is_video {
                return None;
            }
            return android_picker::compress_image_jpeg(path, name, max_dim, jpeg_quality, turns);
        }
        #[cfg(not(any(target_os = "ios", target_os = "macos", target_os = "android")))]
        {
            let _ = (name, mime, is_video, max_dim, jpeg_quality, turns);
            None
        }
    }
    #[cfg(target_arch = "wasm32")]
    {
        let _ = (
            path,
            name,
            mime,
            is_video,
            max_dim,
            jpeg_quality,
            rotation_quarter_turns,
        );
        None
    }
}

/// Compresses in-memory image bytes for Standard (data-saving) upload off the UI thread.
///
/// Uses single-pass hardware-accelerated Apple `ImageIO` + `CoreGraphics` on macOS and iOS
/// (EXIF-aware downscale to `<= max_dim`, optional clockwise 90° `rotation_quarter_turns`,
/// and JPEG encoding at `jpeg_quality`), converting HEIC/HEIF/PNG screenshots into compact
/// cross-platform JPEG. Skips animated GIFs and preserves unrotated originals when the
/// re-encoded JPEG would not save space (except HEIC/HEIF which always transcodes).
pub fn compress_image_bytes_standard(
    bytes: &[u8],
    name: &str,
    mime: &str,
    max_dim: u32,
    jpeg_quality: f32,
    rotation_quarter_turns: u8,
) -> Option<(String, String, Vec<u8>)> {
    if bytes.is_empty() {
        return None;
    }
    let mime_low = mime.trim().to_ascii_lowercase();
    let name_low = name.to_ascii_lowercase();
    if mime_low == "image/gif" || name_low.ends_with(".gif") {
        return None;
    }
    let turns = rotation_quarter_turns % 4;
    #[cfg(any(target_os = "macos", target_os = "ios"))]
    {
        apple_image_codec::compress_image_bytes_jpeg(bytes, name, max_dim, jpeg_quality, turns)
    }
    #[cfg(not(any(target_os = "macos", target_os = "ios")))]
    {
        let _ = (bytes, name, mime, max_dim, jpeg_quality, turns);
        None
    }
}

/// Single-pass hardware rotation for an Original-quality staged file on Apple / Android
/// without re-encoding JPEGs as bloated PNGs (preserves PNG for PNG/WebP and high-quality
/// JPEG `0.95` for JPEG/HEIC).
pub fn rotate_staged_image_original(
    path: &Path,
    name: &str,
    mime: &str,
    rotation_quarter_turns: u8,
) -> Option<(String, String, Vec<u8>)> {
    let turns = rotation_quarter_turns % 4;
    if turns == 0 {
        return None;
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        if !path.is_file() {
            return None;
        }
        let mime_low = mime.trim().to_ascii_lowercase();
        if mime_low == "image/gif" || name.to_ascii_lowercase().ends_with(".gif") {
            return None;
        }
        #[cfg(any(target_os = "ios", target_os = "macos"))]
        {
            return apple_image_codec::rotate_image_path_original(path, name, mime, turns);
        }
        #[cfg(target_os = "android")]
        {
            return android_picker::rotate_image_original(path, name, mime, turns);
        }
        #[cfg(not(any(target_os = "ios", target_os = "macos", target_os = "android")))]
        {
            let _ = (path, name, mime, turns);
            None
        }
    }
    #[cfg(target_arch = "wasm32")]
    {
        let _ = (path, name, mime, turns);
        None
    }
}

/// Single-pass hardware rotation for Original-quality in-memory image bytes on Apple
/// platforms (preserves PNG for PNG/WebP and high-quality JPEG `0.95` for JPEG/HEIC).
pub fn rotate_image_bytes_original(
    bytes: &[u8],
    name: &str,
    mime: &str,
    rotation_quarter_turns: u8,
) -> Option<(String, String, Vec<u8>)> {
    let turns = rotation_quarter_turns % 4;
    if turns == 0 || bytes.is_empty() {
        return None;
    }
    let mime_low = mime.trim().to_ascii_lowercase();
    if mime_low == "image/gif" || name.to_ascii_lowercase().ends_with(".gif") {
        return None;
    }
    #[cfg(any(target_os = "ios", target_os = "macos"))]
    {
        apple_image_codec::rotate_image_bytes_original(bytes, name, mime, turns)
    }
    #[cfg(not(any(target_os = "ios", target_os = "macos")))]
    {
        let _ = (bytes, name, mime, turns);
        None
    }
}

/// Removes a single temporary file created inside OarChat's private media staging cache.
/// Refuses to remove anything outside the staging directory or any symlink.
pub fn cleanup_staging_file(path: &Path) {
    #[cfg(not(target_arch = "wasm32"))]
    {
        media_helpers::remove_if_inside_staging(path);
    }
    #[cfg(target_arch = "wasm32")]
    {
        let _ = path;
    }
}

/// Sweeps stale staging files older than 24 hours left behind by crashes or OS kills.
pub fn sweep_stale_staging_files() {
    #[cfg(not(target_arch = "wasm32"))]
    {
        media_helpers::sweep_staging_dir();
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[allow(dead_code)]
pub(crate) mod media_helpers {
    use super::NativePickedMedia;
    use std::io::{Read as _, Write as _};
    use std::path::{Path, PathBuf};
    use std::sync::Mutex;
    use std::time::{Duration, SystemTime};

    /// Total in-memory budget across all files loaded concurrently in one legacy
    /// in-memory picker batch so multi-select stays safely below iOS Jetsam limits.
    pub(crate) const MAX_BATCH_MEMORY_BYTES: u64 = 128 * 1024 * 1024;
    const MAX_FILENAME_CHARS: usize = 200;
    const STAGING_SUBDIR: &str = "oarchat-media-staging";
    const STAGING_MAX_AGE: Duration = Duration::from_secs(24 * 60 * 60);

    pub(crate) fn staging_root_dir() -> PathBuf {
        #[cfg(target_os = "android")]
        {
            if let Some(dir) = super::android_picker::android_cache_dir() {
                return dir.join(STAGING_SUBDIR);
            }
        }
        std::env::temp_dir().join(STAGING_SUBDIR)
    }

    pub(crate) fn ensure_staging_dir() -> std::io::Result<PathBuf> {
        let dir = staging_root_dir();
        std::fs::create_dir_all(&dir)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let _ = std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700));
        }
        Ok(dir)
    }

    pub(crate) fn allocate_staging_path(ext_hint: &str) -> std::io::Result<PathBuf> {
        let dir = ensure_staging_dir()?;
        let ext = sanitize_extension(ext_hint).unwrap_or("bin");
        Ok(dir.join(format!("m-{}.{}", uuid::Uuid::new_v4(), ext)))
    }

    pub(crate) fn remove_if_inside_staging(path: &Path) {
        let Ok(root) = std::fs::canonicalize(staging_root_dir()) else {
            return;
        };
        let Ok(meta) = std::fs::symlink_metadata(path) else {
            return;
        };
        if meta.file_type().is_symlink() || !meta.is_file() {
            return;
        }
        let Ok(canon) = std::fs::canonicalize(path) else {
            return;
        };
        if canon.starts_with(&root) {
            let _ = std::fs::remove_file(canon);
        }
    }

    pub(crate) fn sweep_staging_dir() {
        let dir = staging_root_dir();
        let Ok(entries) = std::fs::read_dir(&dir) else {
            return;
        };
        let now = SystemTime::now();
        for entry in entries.flatten() {
            let p = entry.path();
            let Ok(meta) = std::fs::symlink_metadata(&p) else {
                continue;
            };
            if !meta.is_file() {
                continue;
            }
            let expired = meta
                .modified()
                .ok()
                .and_then(|m| now.duration_since(m).ok())
                .is_some_and(|age| age > STAGING_MAX_AGE);
            if expired {
                let _ = std::fs::remove_file(&p);
            }
        }
    }

    fn is_bidi_or_invisible_control(c: char) -> bool {
        c.is_control()
            || matches!(
                c,
                '\u{061C}'
                    | '\u{200E}'
                    | '\u{200F}'
                    | '\u{202A}'..='\u{202E}'
                    | '\u{2066}'..='\u{2069}'
                    | '\u{FEFF}'
            )
    }

    pub(crate) fn sanitize_filename_component(raw: &str) -> String {
        let no_ctrl: String = raw
            .chars()
            .filter(|&c| !is_bidi_or_invisible_control(c))
            .collect();
        let leaf = no_ctrl
            .split(['/', '\\'])
            .rfind(|seg| !seg.trim().is_empty())
            .unwrap_or("")
            .trim();
        let mut cleaned = leaf.to_string();
        while cleaned.contains("..") {
            cleaned = cleaned.replace("..", "_");
        }
        let cleaned = cleaned.trim().trim_matches('.');
        if cleaned.is_empty() || cleaned.chars().all(|c| c == '_' || c == '.') {
            return String::new();
        }
        cleaned.chars().take(MAX_FILENAME_CHARS).collect()
    }

    pub(crate) fn sanitize_extension(raw: &str) -> Option<&str> {
        let trimmed = raw.trim().trim_start_matches('.');
        if !trimmed.is_empty()
            && trimmed.len() <= 16
            && trimmed.bytes().all(|b| b.is_ascii_alphanumeric())
        {
            Some(trimmed)
        } else {
            None
        }
    }

    /// Converts EXIF orientation (`1..=8`) into `(cw_degrees, flip_x_first)` for a
    /// `postScale(-1, 1)`-then-`postRotate(deg)` matrix in screen (+X right, +Y down) space.
    pub(crate) fn exif_orientation_to_deg_and_flip(exif_orient: i32) -> (f32, bool) {
        match exif_orient {
            2 => (0.0_f32, true),
            3 => (180.0_f32, false),
            4 => (180.0_f32, true),
            // Transpose: flip X `(x,y)->(-x,y)` then rotate 270° CW `(u,v)->(v,-u)` => `(y,x)`
            5 => (270.0_f32, true),
            6 => (90.0_f32, false),
            // Transverse: flip X `(x,y)->(-x,y)` then rotate 90° CW `(u,v)->(-v,u)` => `(-y,-x)`
            7 => (90.0_f32, true),
            8 => (270.0_f32, false),
            _ => (0.0_f32, false),
        }
    }

    pub(crate) fn replace_extension(name: &str, new_ext: &str) -> String {
        let cleaned = sanitize_filename_component(name);
        let stem = Path::new(&cleaned)
            .file_stem()
            .and_then(|s| s.to_str())
            .filter(|s| !s.trim().is_empty())
            .unwrap_or("media");
        format!("{stem}.{new_ext}")
    }

    pub(crate) fn compose_filename(suggested: &str, temp_path: &str, is_video: bool) -> String {
        let temp_name = Path::new(temp_path)
            .file_name()
            .and_then(|s| s.to_str())
            .map(sanitize_filename_component)
            .unwrap_or_default();
        let temp_ext = Path::new(temp_path)
            .extension()
            .and_then(|s| s.to_str())
            .and_then(sanitize_extension);
        let cleaned = sanitize_filename_component(suggested);
        if !cleaned.is_empty() {
            let p = Path::new(&cleaned);
            let has_stem = p
                .file_stem()
                .and_then(|s| s.to_str())
                .is_some_and(|s| !s.trim().is_empty());
            let has_ext = has_stem
                && p.extension()
                    .and_then(|s| s.to_str())
                    .and_then(sanitize_extension)
                    .is_some();
            if has_ext {
                return cleaned;
            }
            if let Some(ext) = temp_ext {
                return format!("{cleaned}.{ext}");
            }
            return if is_video {
                format!("{cleaned}.mov")
            } else {
                format!("{cleaned}.jpg")
            };
        }
        if !temp_name.is_empty() {
            return temp_name;
        }
        if is_video {
            "video.mov".to_string()
        } else {
            "photo.jpg".to_string()
        }
    }

    pub(crate) fn default_mime_for(path: &str, is_video: bool) -> String {
        let ext = Path::new(path)
            .extension()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        match ext.as_str() {
            "mp4" | "m4v" => "video/mp4".into(),
            "mov" => "video/quicktime".into(),
            "webm" => "video/webm".into(),
            "3gp" => "video/3gpp".into(),
            "mkv" => "video/x-matroska".into(),
            "jpg" | "jpeg" => "image/jpeg".into(),
            "png" => "image/png".into(),
            "gif" => "image/gif".into(),
            "webp" => "image/webp".into(),
            "heic" => "image/heic".into(),
            "heif" => "image/heif".into(),
            "avif" => "image/avif".into(),
            _ if is_video => "video/quicktime".into(),
            _ => "image/jpeg".into(),
        }
    }

    #[allow(dead_code)]
    pub(crate) fn is_video_mime_or_name(mime: &str, name: &str) -> bool {
        let m = mime.trim().to_ascii_lowercase();
        if m.starts_with("video/") {
            return true;
        }
        let ext = Path::new(name)
            .extension()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        matches!(
            ext.as_str(),
            "mp4" | "mov" | "m4v" | "webm" | "mkv" | "3gp" | "3g2" | "avi" | "mpg" | "mpeg"
        )
    }

    /// Streams `src` into a new private staging file on disk bounded by `max_file_bytes`
    /// without allocating the entire payload in memory.
    pub(crate) fn copy_file_to_staging_bounded(
        src: &Path,
        ext_hint: &str,
        max_file_bytes: u64,
    ) -> Result<Result<(PathBuf, u64), u64>, std::io::Error> {
        let mut reader = std::fs::File::open(src)?;
        let meta_len = reader.metadata()?.len();
        if meta_len > max_file_bytes {
            return Ok(Err(meta_len));
        }
        let dst_path = allocate_staging_path(ext_hint)?;
        let mut dst = create_private_file(&dst_path)?;
        let mut buf = [0u8; 64 * 1024];
        let mut total = 0u64;
        let copy_res: Result<Result<u64, u64>, std::io::Error> = (|| {
            loop {
                let n = reader.read(&mut buf)?;
                if n == 0 {
                    break;
                }
                total = total.saturating_add(n as u64);
                if total > max_file_bytes {
                    return Ok(Err(total));
                }
                dst.write_all(&buf[..n])?;
            }
            dst.flush()?;
            Ok(Ok(total))
        })();
        match copy_res {
            Ok(Ok(sz)) => Ok(Ok((dst_path, sz))),
            Ok(Err(oversized)) => {
                drop(dst);
                let _ = std::fs::remove_file(&dst_path);
                Ok(Err(oversized))
            }
            Err(err) => {
                drop(dst);
                let _ = std::fs::remove_file(&dst_path);
                Err(err)
            }
        }
    }

    pub(crate) fn create_private_file(path: &Path) -> std::io::Result<std::fs::File> {
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt as _;
            std::fs::OpenOptions::new()
                .create_new(true)
                .write(true)
                .mode(0o600)
                .open(path)
        }
        #[cfg(not(unix))]
        {
            std::fs::OpenOptions::new()
                .create_new(true)
                .write(true)
                .open(path)
        }
    }

    /// Thread-safe cumulative byte budget shared across concurrent legacy picker reads.
    pub(crate) struct BatchMemoryBudget {
        max_total_bytes: u64,
        used_bytes: Mutex<u64>,
    }

    impl BatchMemoryBudget {
        pub(crate) fn new(max_total_bytes: u64) -> Self {
            Self {
                max_total_bytes,
                used_bytes: Mutex::new(0),
            }
        }

        fn reserve(&self, meta_len: u64, max_file_bytes: u64) -> Option<(u64, u64)> {
            if meta_len > max_file_bytes {
                return None;
            }
            let mut used = self.used_bytes.lock().unwrap_or_else(|e| e.into_inner());
            let remaining = self.max_total_bytes.saturating_sub(*used);
            if meta_len > remaining {
                return None;
            }
            *used = used.saturating_add(meta_len);
            let read_cap = max_file_bytes.min(remaining);
            Some((meta_len, read_cap))
        }

        fn commit(&self, reserved: u64, actual_len: u64) -> bool {
            let mut used = self.used_bytes.lock().unwrap_or_else(|e| e.into_inner());
            let base = used.saturating_sub(reserved);
            if base.saturating_add(actual_len) > self.max_total_bytes {
                *used = base;
                false
            } else {
                *used = base.saturating_add(actual_len);
                true
            }
        }

        fn release(&self, reserved: u64) {
            let mut used = self.used_bytes.lock().unwrap_or_else(|e| e.into_inner());
            *used = used.saturating_sub(reserved);
        }
    }

    pub(crate) fn read_picked_file_bounded(
        path: &Path,
        name: String,
        mime: String,
        max_file_bytes: u64,
        budget: &BatchMemoryBudget,
    ) -> Result<NativePickedMedia, std::io::Error> {
        let mut file = std::fs::File::open(path)?;
        let meta_len = file.metadata()?.len();
        let Some((reserved, read_cap)) = budget.reserve(meta_len, max_file_bytes) else {
            return Ok(NativePickedMedia::TooLarge {
                name,
                size: meta_len,
            });
        };

        let prealloc = (meta_len as usize)
            .min(read_cap as usize)
            .min(4 * 1024 * 1024);
        let mut bytes = Vec::with_capacity(prealloc);
        let read_res = std::io::Read::by_ref(&mut file)
            .take(read_cap.saturating_add(1))
            .read_to_end(&mut bytes);
        if let Err(err) = read_res {
            budget.release(reserved);
            return Err(err);
        }
        let actual_len = bytes.len() as u64;
        if actual_len > read_cap {
            budget.release(reserved);
            drop(bytes);
            return Ok(NativePickedMedia::TooLarge {
                name,
                size: actual_len,
            });
        }
        if !budget.commit(reserved, actual_len) {
            drop(bytes);
            return Ok(NativePickedMedia::TooLarge {
                name,
                size: actual_len,
            });
        }
        Ok(NativePickedMedia::Read { name, mime, bytes })
    }
}

#[cfg(any(target_os = "macos", target_os = "ios"))]
mod apple_image_codec {
    use super::media_helpers::replace_extension;
    use objc2::rc::autoreleasepool;
    use objc2_core_foundation::{CGPoint, CGRect, CGSize};
    use std::ffi::c_void;
    use std::path::Path;

    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        static kCFBooleanTrue: *const c_void;
        static kCFTypeDictionaryKeyCallBacks: u8;
        static kCFTypeDictionaryValueCallBacks: u8;
        fn CFDataCreate(allocator: *const c_void, bytes: *const u8, length: isize)
        -> *const c_void;
        fn CFDataCreateMutable(allocator: *const c_void, capacity: isize) -> *mut c_void;
        fn CFDataGetLength(the_data: *const c_void) -> isize;
        fn CFDataGetBytePtr(the_data: *const c_void) -> *const u8;
        fn CFStringCreateWithCString(
            alloc: *const c_void,
            c_str: *const std::ffi::c_char,
            encoding: u32,
        ) -> *const c_void;
        fn CFURLCreateFromFileSystemRepresentation(
            allocator: *const c_void,
            buffer: *const u8,
            buf_len: isize,
            is_directory: bool,
        ) -> *const c_void;
        fn CFNumberCreate(
            allocator: *const c_void,
            the_type: isize,
            value_ptr: *const c_void,
        ) -> *const c_void;
        fn CFNumberGetValue(number: *const c_void, the_type: isize, value_ptr: *mut c_void)
        -> bool;
        fn CFDictionaryCreate(
            allocator: *const c_void,
            keys: *const *const c_void,
            values: *const *const c_void,
            num_values: isize,
            key_callbacks: *const c_void,
            value_callbacks: *const c_void,
        ) -> *const c_void;
        fn CFDictionaryGetValue(the_dict: *const c_void, key: *const c_void) -> *const c_void;
        fn CFRelease(cf: *const c_void);
    }

    #[link(name = "CoreGraphics", kind = "framework")]
    unsafe extern "C" {
        fn CGImageRelease(image: *const c_void);
        fn CGImageGetWidth(image: *const c_void) -> usize;
        fn CGImageGetHeight(image: *const c_void) -> usize;
        fn CGColorSpaceCreateDeviceRGB() -> *const c_void;
        fn CGColorSpaceRelease(space: *const c_void);
        fn CGBitmapContextCreate(
            data: *mut c_void,
            width: usize,
            height: usize,
            bits_per_component: usize,
            bytes_per_row: usize,
            space: *const c_void,
            bitmap_info: u32,
        ) -> *const c_void;
        fn CGContextTranslateCTM(ctx: *const c_void, tx: f64, ty: f64);
        fn CGContextRotateCTM(ctx: *const c_void, angle: f64);
        fn CGContextDrawImage(ctx: *const c_void, rect: CGRect, image: *const c_void);
        fn CGBitmapContextCreateImage(ctx: *const c_void) -> *const c_void;
        fn CGContextRelease(ctx: *const c_void);
    }

    #[link(name = "ImageIO", kind = "framework")]
    unsafe extern "C" {
        static kCGImageSourceCreateThumbnailFromImageAlways: *const c_void;
        static kCGImageSourceCreateThumbnailWithTransform: *const c_void;
        static kCGImageSourceThumbnailMaxPixelSize: *const c_void;
        static kCGImageDestinationLossyCompressionQuality: *const c_void;
        static kCGImagePropertyPixelWidth: *const c_void;
        static kCGImagePropertyPixelHeight: *const c_void;

        fn CGImageSourceCreateWithURL(url: *const c_void, options: *const c_void) -> *const c_void;
        fn CGImageSourceCreateWithData(
            data: *const c_void,
            options: *const c_void,
        ) -> *const c_void;
        fn CGImageSourceCopyPropertiesAtIndex(
            isrc: *const c_void,
            index: usize,
            options: *const c_void,
        ) -> *const c_void;
        fn CGImageSourceCreateThumbnailAtIndex(
            isrc: *const c_void,
            index: usize,
            options: *const c_void,
        ) -> *const c_void;
        fn CGImageDestinationCreateWithData(
            data: *mut c_void,
            uti: *const c_void,
            count: usize,
            options: *const c_void,
        ) -> *mut c_void;
        fn CGImageDestinationAddImage(
            dest: *mut c_void,
            image: *const c_void,
            properties: *const c_void,
        );
        fn CGImageDestinationFinalize(dest: *mut c_void) -> bool;
    }

    const K_CF_STRING_ENCODING_UTF8: u32 = 0x0800_0100;
    const K_CF_NUMBER_SINT32_TYPE: isize = 3;
    const K_CF_NUMBER_SINT64_TYPE: isize = 4;
    const K_CF_NUMBER_FLOAT64_TYPE: isize = 6;
    const MAX_ORIGINAL_BITMAP_PIXELS: u64 = 64_000_000;
    // kCGImageAlphaPremultipliedLast (1) | kCGBitmapByteOrder32Big (4 << 12)
    const K_CG_BITMAP_RGBA32: u32 = 1 | (4 << 12);

    struct CfGuard(*const c_void);
    impl Drop for CfGuard {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe { CFRelease(self.0) };
            }
        }
    }

    struct CgImageGuard(*const c_void);
    impl Drop for CgImageGuard {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe { CGImageRelease(self.0) };
            }
        }
    }

    struct CgColorSpaceGuard(*const c_void);
    impl Drop for CgColorSpaceGuard {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe { CGColorSpaceRelease(self.0) };
            }
        }
    }

    struct CgContextGuard(*const c_void);
    impl Drop for CgContextGuard {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe { CGContextRelease(self.0) };
            }
        }
    }

    /// Rotates a hardware `CGImageRef` clockwise by `turns` (`1..=3`) using `CGBitmapContext`.
    unsafe fn rotate_cg_image_cw(img: *const c_void, turns: u8) -> Option<CgImageGuard> {
        let w = unsafe { CGImageGetWidth(img) };
        let h = unsafe { CGImageGetHeight(img) };
        if w == 0 || h == 0 || w > 16384 || h > 16384 {
            return None;
        }
        let (out_w, out_h) = if turns % 2 == 1 { (h, w) } else { (w, h) };
        let bpr = out_w.checked_mul(4)?;
        let cs = unsafe { CGColorSpaceCreateDeviceRGB() };
        if cs.is_null() {
            return None;
        }
        let _cs_guard = CgColorSpaceGuard(cs);
        let ctx = unsafe {
            CGBitmapContextCreate(
                std::ptr::null_mut(),
                out_w,
                out_h,
                8,
                bpr,
                cs,
                K_CG_BITMAP_RGBA32,
            )
        };
        if ctx.is_null() {
            return None;
        }
        let _ctx_guard = CgContextGuard(ctx);
        let wf = w as f64;
        let hf = h as f64;
        unsafe {
            match turns % 4 {
                1 => {
                    CGContextTranslateCTM(ctx, 0.0, wf);
                    CGContextRotateCTM(ctx, -std::f64::consts::FRAC_PI_2);
                }
                2 => {
                    CGContextTranslateCTM(ctx, wf, hf);
                    CGContextRotateCTM(ctx, std::f64::consts::PI);
                }
                3 => {
                    CGContextTranslateCTM(ctx, hf, 0.0);
                    CGContextRotateCTM(ctx, std::f64::consts::FRAC_PI_2);
                }
                _ => {}
            }
            let rect = CGRect {
                origin: CGPoint { x: 0.0, y: 0.0 },
                size: CGSize {
                    width: wf,
                    height: hf,
                },
            };
            CGContextDrawImage(ctx, rect, img);
            let out = CGBitmapContextCreateImage(ctx);
            if out.is_null() {
                None
            } else {
                Some(CgImageGuard(out))
            }
        }
    }

    unsafe fn probe_cg_source_dimensions(src: *const c_void) -> Option<(u64, u64)> {
        let props = unsafe { CGImageSourceCopyPropertiesAtIndex(src, 0, std::ptr::null()) };
        if props.is_null() {
            return None;
        }
        let _props_guard = CfGuard(props);
        let w_num = unsafe { CFDictionaryGetValue(props, kCGImagePropertyPixelWidth) };
        let h_num = unsafe { CFDictionaryGetValue(props, kCGImagePropertyPixelHeight) };
        if w_num.is_null() || h_num.is_null() {
            return None;
        }
        let (mut w, mut h) = (0_i64, 0_i64);
        let ok_w = unsafe {
            CFNumberGetValue(w_num, K_CF_NUMBER_SINT64_TYPE, (&mut w as *mut i64).cast())
        };
        let ok_h = unsafe {
            CFNumberGetValue(h_num, K_CF_NUMBER_SINT64_TYPE, (&mut h as *mut i64).cast())
        };
        if !ok_w || !ok_h || w <= 0 || h <= 0 {
            return None;
        }
        Some((w as u64, h as u64))
    }

    unsafe fn encode_cg_source(
        src: *const c_void,
        name: &str,
        orig_len: u64,
        max_dim: Option<u32>,
        jpeg_quality: Option<f32>,
        rotation_quarter_turns: u8,
        skip_if_not_smaller: bool,
    ) -> Option<(String, String, Vec<u8>)> {
        let turns = rotation_quarter_turns % 4;
        // S6-2: Enforce a 64 MP area cap before decoding when preserving original resolution
        // so decompression bombs (e.g. 16384x16384 PNGs) cannot exhaust iOS/macOS memory.
        let max_px = if let Some(d) = max_dim {
            d.clamp(640, 8192) as i32
        } else {
            let (pw, ph) = unsafe { probe_cg_source_dimensions(src) }?;
            if pw.saturating_mul(ph) > MAX_ORIGINAL_BITMAP_PIXELS {
                return None;
            }
            pw.max(ph).min(16384) as i32
        };
        let max_px_num = unsafe {
            CFNumberCreate(
                std::ptr::null(),
                K_CF_NUMBER_SINT32_TYPE,
                (&max_px as *const i32).cast(),
            )
        };
        if max_px_num.is_null() {
            return None;
        }
        let _max_px_guard = CfGuard(max_px_num);

        let keys = [
            unsafe { kCGImageSourceCreateThumbnailFromImageAlways },
            unsafe { kCGImageSourceCreateThumbnailWithTransform },
            unsafe { kCGImageSourceThumbnailMaxPixelSize },
        ];
        let vals = [
            unsafe { kCFBooleanTrue },
            unsafe { kCFBooleanTrue },
            max_px_num,
        ];
        let opts = unsafe {
            CFDictionaryCreate(
                std::ptr::null(),
                keys.as_ptr(),
                vals.as_ptr(),
                3,
                (&raw const kCFTypeDictionaryKeyCallBacks).cast(),
                (&raw const kCFTypeDictionaryValueCallBacks).cast(),
            )
        };
        if opts.is_null() {
            return None;
        }
        let _opts_guard = CfGuard(opts);

        let thumb = unsafe { CGImageSourceCreateThumbnailAtIndex(src, 0, opts) };
        if thumb.is_null() {
            return None;
        }
        let thumb_guard = CgImageGuard(thumb);
        let tw = unsafe { CGImageGetWidth(thumb_guard.0) } as u64;
        let th = unsafe { CGImageGetHeight(thumb_guard.0) } as u64;
        if tw == 0 || th == 0 || tw.saturating_mul(th) > MAX_ORIGINAL_BITMAP_PIXELS {
            return None;
        }
        // Release the pre-rotation CGImage immediately after rotation so peak RAM stays
        // bounded to a single decoded bitmap during JPEG/PNG encoding (S6-2).
        let final_guard = if turns != 0 {
            let rotated = unsafe { rotate_cg_image_cw(thumb_guard.0, turns) }?;
            drop(thumb_guard);
            rotated
        } else {
            thumb_guard
        };
        let final_img = final_guard.0;

        let data = unsafe { CFDataCreateMutable(std::ptr::null(), 0) };
        if data.is_null() {
            return None;
        }
        let _data_guard = CfGuard(data.cast());

        let encode_as_jpeg = jpeg_quality.is_some();
        let uti_cstr = if encode_as_jpeg {
            c"public.jpeg"
        } else {
            c"public.png"
        };
        let uti = unsafe {
            CFStringCreateWithCString(
                std::ptr::null(),
                uti_cstr.as_ptr(),
                K_CF_STRING_ENCODING_UTF8,
            )
        };
        if uti.is_null() {
            return None;
        }
        let _uti_guard = CfGuard(uti);

        let dest = unsafe { CGImageDestinationCreateWithData(data, uti, 1, std::ptr::null()) };
        if dest.is_null() {
            return None;
        }
        let _dest_guard = CfGuard(dest.cast());

        let mut _q_guard = CfGuard(std::ptr::null());
        let mut _dest_opts_guard = CfGuard(std::ptr::null());
        let dest_opts = if let Some(jq) = jpeg_quality {
            let q = f64::from(jq.clamp(0.45, 0.96));
            let q_num = unsafe {
                CFNumberCreate(
                    std::ptr::null(),
                    K_CF_NUMBER_FLOAT64_TYPE,
                    (&q as *const f64).cast(),
                )
            };
            _q_guard = CfGuard(q_num);
            if !q_num.is_null() {
                let dkeys = [unsafe { kCGImageDestinationLossyCompressionQuality }];
                let dvals = [q_num];
                let d = unsafe {
                    CFDictionaryCreate(
                        std::ptr::null(),
                        dkeys.as_ptr(),
                        dvals.as_ptr(),
                        1,
                        (&raw const kCFTypeDictionaryKeyCallBacks).cast(),
                        (&raw const kCFTypeDictionaryValueCallBacks).cast(),
                    )
                };
                _dest_opts_guard = CfGuard(d);
                d
            } else {
                std::ptr::null()
            }
        } else {
            std::ptr::null()
        };

        unsafe {
            CGImageDestinationAddImage(dest, final_img, dest_opts);
            if !CGImageDestinationFinalize(dest) {
                return None;
            }
            let len = CFDataGetLength(data.cast());
            let ptr = CFDataGetBytePtr(data.cast());
            if len <= 0 || ptr.is_null() {
                return None;
            }
            let out_bytes = std::slice::from_raw_parts(ptr, len as usize).to_vec();
            let low = name.to_ascii_lowercase();
            let needs_compat = low.ends_with(".heic") || low.ends_with(".heif");
            if skip_if_not_smaller
                && turns == 0
                && !needs_compat
                && (out_bytes.len() as u64) >= orig_len
            {
                return None;
            }
            if encode_as_jpeg {
                Some((
                    replace_extension(name, "jpg"),
                    "image/jpeg".to_string(),
                    out_bytes,
                ))
            } else {
                Some((
                    replace_extension(name, "png"),
                    "image/png".to_string(),
                    out_bytes,
                ))
            }
        }
    }

    fn create_source_from_path(path: &Path) -> Option<CfGuard> {
        use std::os::unix::ffi::OsStrExt;
        let bytes = path.as_os_str().as_bytes();
        if bytes.is_empty() || bytes.len() > isize::MAX as usize {
            return None;
        }
        unsafe {
            let url = CFURLCreateFromFileSystemRepresentation(
                std::ptr::null(),
                bytes.as_ptr(),
                bytes.len() as isize,
                false,
            );
            if url.is_null() {
                return None;
            }
            let _url_guard = CfGuard(url);
            let src = CGImageSourceCreateWithURL(url, std::ptr::null());
            if src.is_null() {
                None
            } else {
                Some(CfGuard(src))
            }
        }
    }

    fn create_source_from_bytes(bytes: &[u8]) -> Option<CfGuard> {
        if bytes.is_empty() || bytes.len() > isize::MAX as usize {
            return None;
        }
        unsafe {
            let cf_in = CFDataCreate(std::ptr::null(), bytes.as_ptr(), bytes.len() as isize);
            if cf_in.is_null() {
                return None;
            }
            let _in_guard = CfGuard(cf_in);
            let src = CGImageSourceCreateWithData(cf_in, std::ptr::null());
            if src.is_null() {
                None
            } else {
                Some(CfGuard(src))
            }
        }
    }

    fn original_prefers_jpeg(name: &str, mime: &str) -> bool {
        let m = mime.trim().to_ascii_lowercase();
        let low = name.to_ascii_lowercase();
        matches!(
            m.as_str(),
            "image/jpeg" | "image/jpg" | "image/heic" | "image/heif"
        ) || low.ends_with(".jpg")
            || low.ends_with(".jpeg")
            || low.ends_with(".heic")
            || low.ends_with(".heif")
    }

    pub(super) fn compress_image_path_jpeg(
        path: &Path,
        name: &str,
        max_dim: u32,
        jpeg_quality: f32,
        rotation_quarter_turns: u8,
    ) -> Option<(String, String, Vec<u8>)> {
        autoreleasepool(|_| {
            let orig_len = std::fs::metadata(path).ok()?.len();
            let src = create_source_from_path(path)?;
            unsafe {
                encode_cg_source(
                    src.0,
                    name,
                    orig_len,
                    Some(max_dim),
                    Some(jpeg_quality),
                    rotation_quarter_turns,
                    true,
                )
            }
        })
    }

    pub(super) fn compress_image_bytes_jpeg(
        bytes: &[u8],
        name: &str,
        max_dim: u32,
        jpeg_quality: f32,
        rotation_quarter_turns: u8,
    ) -> Option<(String, String, Vec<u8>)> {
        autoreleasepool(|_| {
            let orig_len = bytes.len() as u64;
            let src = create_source_from_bytes(bytes)?;
            unsafe {
                encode_cg_source(
                    src.0,
                    name,
                    orig_len,
                    Some(max_dim),
                    Some(jpeg_quality),
                    rotation_quarter_turns,
                    true,
                )
            }
        })
    }

    pub(super) fn rotate_image_path_original(
        path: &Path,
        name: &str,
        mime: &str,
        rotation_quarter_turns: u8,
    ) -> Option<(String, String, Vec<u8>)> {
        autoreleasepool(|_| {
            let orig_len = std::fs::metadata(path).ok()?.len();
            let src = create_source_from_path(path)?;
            let jq = original_prefers_jpeg(name, mime).then_some(0.95);
            unsafe {
                encode_cg_source(
                    src.0,
                    name,
                    orig_len,
                    None,
                    jq,
                    rotation_quarter_turns,
                    false,
                )
            }
        })
    }

    pub(super) fn rotate_image_bytes_original(
        bytes: &[u8],
        name: &str,
        mime: &str,
        rotation_quarter_turns: u8,
    ) -> Option<(String, String, Vec<u8>)> {
        autoreleasepool(|_| {
            let orig_len = bytes.len() as u64;
            let src = create_source_from_bytes(bytes)?;
            let jq = original_prefers_jpeg(name, mime).then_some(0.95);
            unsafe {
                encode_cg_source(
                    src.0,
                    name,
                    orig_len,
                    None,
                    jq,
                    rotation_quarter_turns,
                    false,
                )
            }
        })
    }
}

#[cfg(target_os = "ios")]
mod ios_picker {
    use super::media_helpers::{
        BatchMemoryBudget, MAX_BATCH_MEMORY_BYTES, allocate_staging_path, compose_filename,
        copy_file_to_staging_bounded, create_private_file, default_mime_for,
        read_picked_file_bounded, replace_extension, sweep_staging_dir,
    };
    use super::{
        DismissalResultGate, NativeCameraMode, NativeCameraOutcome, NativeMediaPickerOptions,
        NativeMediaProgress, NativePickedMedia,
    };
    use crate::share::{apple_helpers, ios_impl};
    use block2::RcBlock;
    use core::ffi::c_void;
    use objc2::{
        DefinedClass, Encode, Encoding, MainThreadMarker, MainThreadOnly, RefEncode, define_class,
        msg_send,
        rc::{Allocated, Retained, autoreleasepool},
        runtime::{AnyClass, AnyObject, Bool, NSObject, NSObjectProtocol},
    };
    use std::cell::{Cell, RefCell};
    use std::ffi::{CStr, CString};
    use std::io::Write as _;
    use std::path::Path;
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
    use std::sync::{Arc, Condvar, Mutex};
    use std::time::Duration;

    #[link(name = "PhotosUI", kind = "framework")]
    unsafe extern "C" {}

    #[link(name = "AVFoundation", kind = "framework")]
    unsafe extern "C" {}

    #[link(name = "UIKit", kind = "framework")]
    unsafe extern "C" {
        fn UIImageJPEGRepresentation(image: *const AnyObject, quality: f64) -> *mut AnyObject;
    }

    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        static kCFBooleanTrue: *const c_void;
        static kCFTypeDictionaryKeyCallBacks: u8;
        static kCFTypeDictionaryValueCallBacks: u8;
        fn CFDataCreateMutable(allocator: *const c_void, capacity: isize) -> *mut c_void;
        fn CFDataGetLength(the_data: *const c_void) -> isize;
        fn CFDataGetBytePtr(the_data: *const c_void) -> *const u8;
        fn CFStringCreateWithCString(
            alloc: *const c_void,
            c_str: *const std::ffi::c_char,
            encoding: u32,
        ) -> *const c_void;
        fn CFNumberCreate(
            allocator: *const c_void,
            the_type: isize,
            value_ptr: *const c_void,
        ) -> *const c_void;
        fn CFNumberGetValue(number: *const c_void, the_type: isize, value_ptr: *mut c_void)
        -> bool;
        fn CFDictionaryCreate(
            allocator: *const c_void,
            keys: *const *const c_void,
            values: *const *const c_void,
            num_values: isize,
            key_callbacks: *const c_void,
            value_callbacks: *const c_void,
        ) -> *const c_void;
        fn CFDictionaryGetValue(dict: *const c_void, key: *const c_void) -> *const c_void;
        fn CFRelease(cf: *const c_void);
    }

    #[link(name = "CoreGraphics", kind = "framework")]
    unsafe extern "C" {
        fn CGImageRelease(image: *const c_void);
    }

    #[link(name = "ImageIO", kind = "framework")]
    unsafe extern "C" {
        static kCGImageSourceCreateThumbnailFromImageAlways: *const c_void;
        static kCGImageSourceCreateThumbnailWithTransform: *const c_void;
        static kCGImageSourceThumbnailMaxPixelSize: *const c_void;
        static kCGImagePropertyPixelWidth: *const c_void;
        static kCGImagePropertyPixelHeight: *const c_void;
        static kCGImagePropertyOrientation: *const c_void;
        static kCGImageDestinationLossyCompressionQuality: *const c_void;

        fn CGImageSourceCreateWithURL(url: *const c_void, options: *const c_void) -> *const c_void;
        fn CGImageSourceCopyPropertiesAtIndex(
            isrc: *const c_void,
            index: usize,
            options: *const c_void,
        ) -> *const c_void;
        fn CGImageSourceCreateThumbnailAtIndex(
            isrc: *const c_void,
            index: usize,
            options: *const c_void,
        ) -> *const c_void;
        fn CGImageDestinationCreateWithData(
            data: *mut c_void,
            uti: *const c_void,
            count: usize,
            options: *const c_void,
        ) -> *mut c_void;
        fn CGImageDestinationAddImage(
            dest: *mut c_void,
            image: *const c_void,
            properties: *const c_void,
        );
        fn CGImageDestinationFinalize(dest: *mut c_void) -> bool;
    }

    const K_CF_STRING_ENCODING_UTF8: u32 = 0x0800_0100;
    const K_CF_NUMBER_SINT32_TYPE: isize = 3;
    const K_CF_NUMBER_FLOAT64_TYPE: isize = 6;
    const CM_TIME_FLAGS_VALID: u32 = 1;
    const CM_TIME_FLAGS_NON_NUMERIC_MASK: u32 = 4 | 8 | 16;

    #[repr(C)]
    #[derive(Clone, Copy, Debug)]
    struct CMTime {
        value: i64,
        timescale: i32,
        flags: u32,
        epoch: i64,
    }

    impl CMTime {
        fn seconds(self) -> Option<f64> {
            let valid = (self.flags & CM_TIME_FLAGS_VALID) != 0;
            let numeric = (self.flags & CM_TIME_FLAGS_NON_NUMERIC_MASK) == 0;
            if valid && numeric && self.timescale > 0 && self.value >= 0 {
                Some(self.value as f64 / self.timescale as f64)
            } else {
                None
            }
        }
    }

    unsafe impl Encode for CMTime {
        const ENCODING: Encoding = Encoding::Struct(
            "?",
            &[i64::ENCODING, i32::ENCODING, u32::ENCODING, i64::ENCODING],
        );
    }

    unsafe impl RefEncode for CMTime {
        const ENCODING_REF: Encoding = Encoding::Pointer(&Self::ENCODING);
    }

    struct CfGuard(*const c_void);
    impl Drop for CfGuard {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe { CFRelease(self.0) };
            }
        }
    }

    struct CgImageGuard(*const c_void);
    impl Drop for CgImageGuard {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe { CGImageRelease(self.0) };
            }
        }
    }

    type ProgressCallback = Arc<dyn Fn(NativeMediaProgress) + Send + Sync>;
    type DoneCallback =
        Arc<Mutex<Option<Box<dyn FnOnce(Option<Vec<NativePickedMedia>>) + Send + 'static>>>>;
    type CameraDoneCallback =
        Arc<Mutex<Option<Box<dyn FnOnce(NativeCameraOutcome) + Send + 'static>>>>;

    static NEXT_PICKER_ID: AtomicU64 = AtomicU64::new(1);
    /// Single-flight gate across the Engine-thread -> Main-queue dispatch gap so rapid
    /// double-taps on `[🖼]` / Camera cannot queue overlapping UIKit modal presentations.
    static NATIVE_PICKER_PRESENTATION_LOCK: AtomicBool = AtomicBool::new(false);

    struct ProgressBatch {
        id: u64,
        total: usize,
        entries: Vec<(String, Retained<AnyObject>)>,
        completed: Arc<std::sync::atomic::AtomicUsize>,
        done: Arc<AtomicBool>,
        on_progress: ProgressCallback,
    }

    struct ShownPickerEntry {
        id: u64,
        picker: Retained<AnyObject>,
        delegate: Retained<MediaPickerDelegate>,
        installed_sheet_delegate: Cell<bool>,
    }

    struct ShownCameraEntry {
        id: u64,
        picker: Retained<AnyObject>,
        delegate: Retained<CameraPickerDelegate>,
    }

    thread_local! {
        static SHOWN_PICKERS: RefCell<Vec<ShownPickerEntry>> =
            const { RefCell::new(Vec::new()) };
        static SHOWN_CAMERAS: RefCell<Vec<ShownCameraEntry>> =
            const { RefCell::new(Vec::new()) };
        static ACTIVE_PROGRESS: RefCell<Vec<ProgressBatch>> = const { RefCell::new(Vec::new()) };
    }

    pub(crate) fn is_picker_lock_held() -> bool {
        NATIVE_PICKER_PRESENTATION_LOCK.load(Ordering::Acquire)
    }

    pub(super) fn acquire_external_picker_slot_on_main(
        retries_left: u8,
        on_done: Arc<
            Mutex<Option<Box<dyn FnOnce(Option<super::IosExternalPickerSlot>) + Send + 'static>>>,
        >,
    ) {
        let finish = |slot: Option<super::IosExternalPickerSlot>| {
            if let Some(cb) = on_done.lock().unwrap_or_else(|e| e.into_inner()).take() {
                cb(slot);
            }
        };
        reap_detached_entries_on_main();
        match unsafe { ios_impl::root_vc_for_presentation() } {
            ios_impl::RootPresentationTarget::Ready(_) => {
                if super::EXTERNAL_PICKER_IN_FLIGHT
                    .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                    .is_ok()
                {
                    finish(Some(super::IosExternalPickerSlot { armed: true }));
                } else {
                    finish(None);
                }
            }
            ios_impl::RootPresentationTarget::Busy if retries_left > 0 => {
                let when = dispatch2::DispatchTime::NOW.time(200_000_000);
                let _ = dispatch2::DispatchQueue::main().after(when, move || {
                    acquire_external_picker_slot_on_main(retries_left - 1, on_done);
                });
            }
            ios_impl::RootPresentationTarget::Busy
            | ios_impl::RootPresentationTarget::Unavailable => {
                finish(None);
            }
        }
    }

    pub(crate) fn clear_stale_picker_state_on_main() {
        SHOWN_PICKERS.with_borrow_mut(|shown| {
            for entry in shown.drain(..) {
                unsafe {
                    detach_picker_delegates(&entry.picker, entry.installed_sheet_delegate.get())
                };
                finish_once(&entry.delegate.ivars().on_done, Some(Vec::new()));
            }
        });
        SHOWN_CAMERAS.with_borrow_mut(|shown| {
            for entry in shown.drain(..) {
                let nil_obj: *const AnyObject = std::ptr::null();
                let _: () = unsafe { msg_send![&*entry.picker, setDelegate: nil_obj] };
                finish_camera_once(
                    &entry.delegate.ivars().on_done,
                    NativeCameraOutcome::Cancelled,
                );
            }
        });
        NATIVE_PICKER_PRESENTATION_LOCK.store(false, Ordering::Release);
    }

    /// Reaps any tracked picker/camera whose `presentingViewController` is already `nil`
    /// (for example if UIKit dismissed a sheet without firing a delegate callback), preventing
    /// `NATIVE_PICKER_PRESENTATION_LOCK` from ever wedging permanently.
    fn reap_detached_entries_on_main() {
        SHOWN_PICKERS.with_borrow_mut(|shown| {
            let mut i = 0;
            while i < shown.len() {
                let presenter: Option<Retained<AnyObject>> =
                    unsafe { msg_send![&*shown[i].picker, presentingViewController] };
                let being_presented: Bool =
                    unsafe { msg_send![&*shown[i].picker, isBeingPresented] };
                if presenter.is_none() && !being_presented.as_bool() {
                    let entry = shown.remove(i);
                    unsafe {
                        detach_picker_delegates(
                            &entry.picker,
                            entry.installed_sheet_delegate.get(),
                        );
                    }
                    finish_once(&entry.delegate.ivars().on_done, Some(Vec::new()));
                } else {
                    i += 1;
                }
            }
        });
        SHOWN_CAMERAS.with_borrow_mut(|shown| {
            let mut i = 0;
            while i < shown.len() {
                let presenter: Option<Retained<AnyObject>> =
                    unsafe { msg_send![&*shown[i].picker, presentingViewController] };
                let being_presented: Bool =
                    unsafe { msg_send![&*shown[i].picker, isBeingPresented] };
                if presenter.is_none() && !being_presented.as_bool() {
                    let entry = shown.remove(i);
                    let nil_obj: *const AnyObject = std::ptr::null();
                    let _: () = unsafe { msg_send![&*entry.picker, setDelegate: nil_obj] };
                    finish_camera_once(
                        &entry.delegate.ivars().on_done,
                        NativeCameraOutcome::Cancelled,
                    );
                } else {
                    i += 1;
                }
            }
        });
        let still_open = SHOWN_PICKERS.with_borrow(|s| !s.is_empty())
            || SHOWN_CAMERAS.with_borrow(|s| !s.is_empty());
        if !still_open {
            NATIVE_PICKER_PRESENTATION_LOCK.store(false, Ordering::Release);
        }
    }

    unsafe fn detach_picker_delegates(picker: &AnyObject, detach_sheet_delegate: bool) {
        let nil_obj: *const AnyObject = std::ptr::null();
        let _: () = unsafe { msg_send![picker, setDelegate: nil_obj] };
        if detach_sheet_delegate {
            let sheet: Option<Retained<AnyObject>> =
                unsafe { msg_send![picker, presentationController] };
            if let Some(sheet) = sheet {
                let _: () = unsafe { msg_send![&*sheet, setDelegate: nil_obj] };
            }
        }
    }

    unsafe fn attach_sheet_delegate_if_empty(
        picker: &AnyObject,
        delegate: &MediaPickerDelegate,
    ) -> bool {
        let sheet: Option<Retained<AnyObject>> =
            unsafe { msg_send![picker, presentationController] };
        let Some(sheet) = sheet else {
            return false;
        };
        let existing: Option<Retained<AnyObject>> = unsafe { msg_send![&*sheet, delegate] };
        if existing.is_none() {
            let _: () = unsafe { msg_send![&*sheet, setDelegate: delegate] };
            true
        } else {
            false
        }
    }

    fn finish_shown_picker_cleanup(id: u64) {
        SHOWN_PICKERS.with_borrow_mut(|shown| {
            if let Some(pos) = shown.iter().position(|e| e.id == id) {
                let entry = shown.remove(pos);
                unsafe {
                    detach_picker_delegates(&entry.picker, entry.installed_sheet_delegate.get());
                }
            }
        });
        let still_open = SHOWN_PICKERS.with_borrow(|s| !s.is_empty())
            || SHOWN_CAMERAS.with_borrow(|s| !s.is_empty());
        if !still_open {
            NATIVE_PICKER_PRESENTATION_LOCK.store(false, Ordering::Release);
        }
    }

    fn finish_shown_camera_cleanup(id: u64) {
        SHOWN_CAMERAS.with_borrow_mut(|shown| {
            if let Some(pos) = shown.iter().position(|e| e.id == id) {
                let entry = shown.remove(pos);
                let nil_obj: *const AnyObject = std::ptr::null();
                let _: () = unsafe { msg_send![&*entry.picker, setDelegate: nil_obj] };
            }
        });
        let still_open = SHOWN_PICKERS.with_borrow(|s| !s.is_empty())
            || SHOWN_CAMERAS.with_borrow(|s| !s.is_empty());
        if !still_open {
            NATIVE_PICKER_PRESENTATION_LOCK.store(false, Ordering::Release);
        }
    }

    /// Safely dismisses a presented picker/camera VC without racing an in-flight
    /// presentation or double-dismissing an interactive swipe-down, retaining the delegate
    /// until UIKit's dismissal completion actually runs and then invoking `on_dismissed`.
    fn dismiss_picker_entry_safely(
        id: u64,
        is_camera: bool,
        retries_left: u8,
        on_dismissed: Arc<Mutex<Option<Box<dyn FnOnce() + Send + 'static>>>>,
    ) {
        let picker: Option<Retained<AnyObject>> = if is_camera {
            SHOWN_CAMERAS
                .with_borrow(|shown| shown.iter().find(|e| e.id == id).map(|e| e.picker.clone()))
        } else {
            SHOWN_PICKERS
                .with_borrow(|shown| shown.iter().find(|e| e.id == id).map(|e| e.picker.clone()))
        };
        let cleanup_and_notify = {
            let on_dismissed = on_dismissed.clone();
            move || {
                if is_camera {
                    finish_shown_camera_cleanup(id);
                } else {
                    finish_shown_picker_cleanup(id);
                }
                if let Some(cb) = on_dismissed
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .take()
                {
                    cb();
                }
            }
        };
        let Some(picker) = picker else {
            cleanup_and_notify();
            return;
        };
        unsafe {
            let presenter: Option<Retained<AnyObject>> =
                msg_send![&*picker, presentingViewController];
            if presenter.is_none() {
                cleanup_and_notify();
                return;
            }
            let being_dismissed: Bool = msg_send![&*picker, isBeingDismissed];
            let being_presented: Bool = msg_send![&*picker, isBeingPresented];
            let coord: Option<Retained<AnyObject>> = msg_send![&*picker, transitionCoordinator];
            if being_dismissed.as_bool() {
                // Already dismissing (e.g., interactive swipe-down); never double-dismiss.
                if let Some(coord) = coord {
                    let nil_anim: *const AnyObject = std::ptr::null();
                    let on_d = on_dismissed.clone();
                    let wait = RcBlock::new(move |_ctx: *mut AnyObject| {
                        let on_d = on_d.clone();
                        dispatch2::DispatchQueue::main().exec_async(move || {
                            if is_camera {
                                finish_shown_camera_cleanup(id);
                            } else {
                                finish_shown_picker_cleanup(id);
                            }
                            if let Some(cb) = on_d.lock().unwrap_or_else(|e| e.into_inner()).take()
                            {
                                cb();
                            }
                        });
                    });
                    let scheduled: Bool = msg_send![
                        &*coord,
                        animateAlongsideTransition: nil_anim,
                        completion: &*wait
                    ];
                    if scheduled.as_bool() {
                        return;
                    }
                }
                dispatch2::DispatchQueue::main().exec_async(cleanup_and_notify);
                return;
            }
            if (being_presented.as_bool() || coord.is_some()) && retries_left > 0 {
                // Presentation transition still running: wait for it to finish before dismissing,
                // otherwise UIKit silently drops `dismissViewControllerAnimated:` and traps the sheet.
                if let Some(coord) = coord {
                    let nil_anim: *const AnyObject = std::ptr::null();
                    let on_d = on_dismissed.clone();
                    let wait = RcBlock::new(move |_ctx: *mut AnyObject| {
                        let on_d = on_d.clone();
                        dispatch2::DispatchQueue::main().exec_async(move || {
                            dismiss_picker_entry_safely(id, is_camera, retries_left - 1, on_d);
                        });
                    });
                    let scheduled: Bool = msg_send![
                        &*coord,
                        animateAlongsideTransition: nil_anim,
                        completion: &*wait
                    ];
                    if scheduled.as_bool() {
                        return;
                    }
                }
                let when = dispatch2::DispatchTime::NOW.time(120_000_000);
                let _ = dispatch2::DispatchQueue::main().after(when, move || {
                    dismiss_picker_entry_safely(id, is_camera, retries_left - 1, on_dismissed);
                });
                return;
            }
            let done = RcBlock::new(move || {
                if is_camera {
                    finish_shown_camera_cleanup(id);
                } else {
                    finish_shown_picker_cleanup(id);
                }
                if let Some(cb) = on_dismissed
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .take()
                {
                    cb();
                }
            });
            let _: () = msg_send![
                &*picker,
                dismissViewControllerAnimated: Bool::YES,
                completion: &*done
            ];
        }
    }

    struct DelegateIvars {
        id: u64,
        dismissed: Cell<bool>,
        options: NativeMediaPickerOptions,
        on_progress: ProgressCallback,
        on_done: DoneCallback,
    }

    struct CameraDelegateIvars {
        id: u64,
        dismissed: Cell<bool>,
        max_bytes: u64,
        on_done: CameraDoneCallback,
    }

    fn finish_once(cb: &DoneCallback, result: Option<Vec<NativePickedMedia>>) {
        if let Some(done) = cb.lock().unwrap_or_else(|e| e.into_inner()).take() {
            done(result);
        }
    }

    fn finish_camera_once(cb: &CameraDoneCallback, outcome: NativeCameraOutcome) {
        if let Some(done) = cb.lock().unwrap_or_else(|e| e.into_inner()).take() {
            done(outcome);
        }
    }

    unsafe fn nsstring_to_rust(obj: &AnyObject) -> Option<String> {
        let ptr: *const std::ffi::c_char = unsafe { msg_send![obj, UTF8String] };
        if ptr.is_null() {
            return None;
        }
        Some(
            unsafe { CStr::from_ptr(ptr) }
                .to_string_lossy()
                .into_owned(),
        )
    }

    unsafe fn nsurl_from_path(path: &Path) -> Option<Retained<AnyObject>> {
        let s = path.to_str()?;
        let ns_path = unsafe { apple_helpers::nsstring_from_str(s) }?;
        let url_cls = AnyClass::get(c"NSURL")?;
        unsafe { msg_send![url_cls, fileURLWithPath: &*ns_path] }
    }

    unsafe fn describe_nserror(err: &AnyObject) -> String {
        let code: isize = unsafe { msg_send![err, code] };
        let domain_obj: Option<Retained<AnyObject>> = unsafe { msg_send![err, domain] };
        let domain = domain_obj
            .as_deref()
            .and_then(|s| unsafe { nsstring_to_rust(s) })
            .unwrap_or_else(|| "NSError".into());
        let desc_obj: Option<Retained<AnyObject>> = unsafe { msg_send![err, localizedDescription] };
        let desc = desc_obj
            .as_deref()
            .and_then(|s| unsafe { nsstring_to_rust(s) })
            .unwrap_or_default();
        if desc.is_empty() {
            format!("{domain} ({code})")
        } else {
            format!("{domain} ({code}): {desc}")
        }
    }

    fn probe_image_dimensions(path: &Path) -> (Option<u32>, Option<u32>) {
        autoreleasepool(|_| unsafe {
            let Some(url) = nsurl_from_path(path) else {
                return (None, None);
            };
            let src = CGImageSourceCreateWithURL(Retained::as_ptr(&url).cast(), std::ptr::null());
            if src.is_null() {
                return (None, None);
            }
            let _src_guard = CfGuard(src);
            let props = CGImageSourceCopyPropertiesAtIndex(src, 0, std::ptr::null());
            if props.is_null() {
                return (None, None);
            }
            let _props_guard = CfGuard(props);
            let mut w: i32 = 0;
            let mut h: i32 = 0;
            let mut orient: i32 = 1;
            let w_num = CFDictionaryGetValue(props, kCGImagePropertyPixelWidth);
            let h_num = CFDictionaryGetValue(props, kCGImagePropertyPixelHeight);
            let o_num = CFDictionaryGetValue(props, kCGImagePropertyOrientation);
            let w_ok = !w_num.is_null()
                && CFNumberGetValue(w_num, K_CF_NUMBER_SINT32_TYPE, (&mut w as *mut i32).cast());
            let h_ok = !h_num.is_null()
                && CFNumberGetValue(h_num, K_CF_NUMBER_SINT32_TYPE, (&mut h as *mut i32).cast());
            if !o_num.is_null() {
                let _ = CFNumberGetValue(
                    o_num,
                    K_CF_NUMBER_SINT32_TYPE,
                    (&mut orient as *mut i32).cast(),
                );
            }
            let (ow, oh) = (
                (w_ok && w > 0).then_some(w as u32),
                (h_ok && h > 0).then_some(h as u32),
            );
            // EXIF orientations 5..=8 rotate 90°/270°, swapping display width and height.
            if matches!(orient, 5..=8) {
                (oh, ow)
            } else {
                (ow, oh)
            }
        })
    }

    fn probe_video_duration(path: &Path) -> Option<f64> {
        autoreleasepool(|_| unsafe {
            let url = nsurl_from_path(path)?;
            let asset_cls = AnyClass::get(c"AVURLAsset")?;
            let asset: Option<Retained<AnyObject>> = msg_send![asset_cls, assetWithURL: &*url];
            let asset = asset?;
            let dur: CMTime = msg_send![&*asset, duration];
            dur.seconds().filter(|&s| s > 0.05)
        })
    }

    pub(super) fn compress_video_mp4(path: &Path, name: &str) -> Option<(String, String, Vec<u8>)> {
        let orig_len = std::fs::metadata(path).ok()?.len();
        // Small MP4 clips (< 8 MiB) do not need re-encoding latency.
        let is_mov = name.to_ascii_lowercase().ends_with(".mov");
        if orig_len < 8 * 1024 * 1024 && !is_mov {
            return None;
        }
        let out_path = allocate_staging_path("mp4").ok()?;
        let _ = std::fs::remove_file(&out_path);
        struct RemoveOnDrop(std::path::PathBuf);
        impl Drop for RemoveOnDrop {
            fn drop(&mut self) {
                let _ = std::fs::remove_file(&self.0);
            }
        }
        let _guard = RemoveOnDrop(out_path.clone());

        let exported_ok = autoreleasepool(|_| unsafe {
            let in_url = nsurl_from_path(path)?;
            let out_url = nsurl_from_path(&out_path)?;
            let asset_cls = AnyClass::get(c"AVURLAsset")?;
            let export_cls = AnyClass::get(c"AVAssetExportSession")?;
            let asset: Option<Retained<AnyObject>> = msg_send![asset_cls, assetWithURL: &*in_url];
            let asset = asset?;

            let preset_name = if orig_len > 60 * 1024 * 1024 {
                "AVAssetExportPreset1280x720"
            } else {
                "AVAssetExportPreset1920x1080"
            };
            let preset = apple_helpers::nsstring_from_str(preset_name)?;
            let session: Option<Retained<AnyObject>> = msg_send![
                export_cls,
                exportSessionWithAsset: &*asset,
                presetName: &*preset
            ];
            let session = session?;

            let mp4_uti = apple_helpers::nsstring_from_str("public.mpeg-4")?;
            let supported_types: Option<Retained<AnyObject>> =
                msg_send![&*session, supportedFileTypes];
            let supports_mp4 = supported_types.is_some_and(|arr| {
                let ok: Bool = msg_send![&*arr, containsObject: &*mp4_uti];
                ok.as_bool()
            });
            if !supports_mp4 {
                return None;
            }
            let _: () = msg_send![&*session, setOutputURL: &*out_url];
            let _: () = msg_send![&*session, setOutputFileType: &*mp4_uti];
            let _: () = msg_send![&*session, setShouldOptimizeForNetworkUse: Bool::YES];

            let signal = Arc::new((Mutex::new(false), Condvar::new()));
            let sig_clone = signal.clone();
            let handler = RcBlock::new(move || {
                let (lock, cvar) = &*sig_clone;
                let mut done = lock.lock().unwrap_or_else(|e| e.into_inner());
                *done = true;
                cvar.notify_all();
            });
            let _: () = msg_send![&*session, exportAsynchronouslyWithCompletionHandler: &*handler];

            let (lock, cvar) = &*signal;
            let mut done = lock.lock().unwrap_or_else(|e| e.into_inner());
            let deadline = std::time::Instant::now() + Duration::from_secs(90);
            while !*done {
                let remaining = deadline.saturating_duration_since(std::time::Instant::now());
                if remaining.is_zero() {
                    let _: () = msg_send![&*session, cancelExport];
                    return None;
                }
                let (next, res) = cvar
                    .wait_timeout(done, remaining)
                    .unwrap_or_else(|e| e.into_inner());
                done = next;
                if res.timed_out() && !*done {
                    let _: () = msg_send![&*session, cancelExport];
                    return None;
                }
            }
            // AVAssetExportSessionStatusCompleted = 3
            let status: isize = msg_send![&*session, status];
            Some(status == 3)
        })
        .unwrap_or(false);

        if !exported_ok {
            return None;
        }
        // S6-3: Check output file size on disk BEFORE calling `std::fs::read` so large
        // exported MP4 clips cannot trigger iOS jetsam OOM kills.
        let out_meta = std::fs::symlink_metadata(&out_path).ok()?;
        if out_meta.file_type().is_symlink() || !out_meta.is_file() {
            return None;
        }
        let out_len = out_meta.len();
        if out_len == 0 || out_len > MAX_BATCH_MEMORY_BYTES || (!is_mov && out_len >= orig_len) {
            return None;
        }
        let bytes = std::fs::read(&out_path).ok()?;
        if bytes.is_empty()
            || (bytes.len() as u64) > MAX_BATCH_MEMORY_BYTES
            || (!is_mov && (bytes.len() as u64) >= orig_len)
        {
            return None;
        }
        Some((
            replace_extension(name, "mp4"),
            "video/mp4".to_string(),
            bytes,
        ))
    }

    pub(super) fn open_ios_settings() {
        dispatch2::DispatchQueue::main().exec_async(|| unsafe {
            let (Some(app_cls), Some(url_cls), Some(url_str)) = (
                AnyClass::get(c"UIApplication"),
                AnyClass::get(c"NSURL"),
                apple_helpers::nsstring_from_str("app-settings:"),
            ) else {
                return;
            };
            let app: Option<Retained<AnyObject>> = msg_send![app_cls, sharedApplication];
            let url: Option<Retained<AnyObject>> = msg_send![url_cls, URLWithString: &*url_str];
            let (Some(app), Some(url)) = (app, url) else {
                return;
            };
            let empty_dict_cls = AnyClass::get(c"NSDictionary");
            let opts: Option<Retained<AnyObject>> =
                empty_dict_cls.and_then(|cls| msg_send![cls, dictionary]);
            let nil_cb: *const AnyObject = std::ptr::null();
            if let Some(opts) = opts {
                let _: () = msg_send![
                    &*app,
                    openURL: &*url,
                    options: &*opts,
                    completionHandler: nil_cb
                ];
            }
        });
    }

    struct ReadingState {
        items: Vec<Option<NativePickedMedia>>,
        left: usize,
        completed: Arc<std::sync::atomic::AtomicUsize>,
        done_flag: Arc<AtomicBool>,
        progress_batch_id: u64,
        on_done: DoneCallback,
    }

    fn spawn_progress_poller(batch_id: u64, done_flag: Arc<AtomicBool>) {
        let _ = std::thread::Builder::new()
            .name("oarchat-ios-picker-prog".into())
            .spawn(move || {
                while !done_flag.load(Ordering::Acquire) {
                    std::thread::sleep(Duration::from_millis(120));
                    if done_flag.load(Ordering::Acquire) {
                        break;
                    }
                    dispatch2::DispatchQueue::main().exec_async(move || {
                        ACTIVE_PROGRESS.with_borrow(|batches| {
                            let Some(b) = batches.iter().find(|x| x.id == batch_id) else {
                                return;
                            };
                            if b.done.load(Ordering::Acquire) || b.total == 0 {
                                return;
                            }
                            let mut sum = 0.0f64;
                            let mut cur_name = String::new();
                            for (nm, prog) in &b.entries {
                                let frac: f64 = unsafe { msg_send![&**prog, fractionCompleted] };
                                let clamped = if frac.is_finite() {
                                    frac.clamp(0.0, 1.0)
                                } else {
                                    0.0
                                };
                                sum += clamped;
                                if clamped < 0.99 && cur_name.is_empty() {
                                    cur_name = nm.clone();
                                }
                            }
                            let completed = b.completed.load(Ordering::Acquire).min(b.total);
                            let overall = if b.entries.is_empty() {
                                completed as f32 / b.total as f32
                            } else {
                                ((sum / b.total as f64) as f32).clamp(0.0, 0.99)
                            };
                            (b.on_progress)(NativeMediaProgress {
                                completed,
                                total: b.total,
                                current_name: cur_name,
                                fraction: overall,
                            });
                        });
                    });
                }
                dispatch2::DispatchQueue::main().exec_async(move || {
                    ACTIVE_PROGRESS.with_borrow_mut(|batches| {
                        batches.retain(|x| x.id != batch_id);
                    });
                });
            });
    }

    fn spawn_sweep_staging_dir() {
        let _ = std::thread::Builder::new()
            .name("oarchat-ios-sweep".into())
            .spawn(sweep_staging_dir);
    }

    fn read_results(
        results: &AnyObject,
        options: NativeMediaPickerOptions,
        on_progress: ProgressCallback,
        on_done: DoneCallback,
    ) {
        let count: usize = unsafe { msg_send![results, count] };
        if count == 0 {
            finish_once(&on_done, Some(Vec::new()));
            return;
        }
        let Some(uti_movie) = (unsafe { apple_helpers::nsstring_from_str("public.movie") }) else {
            finish_once(&on_done, Some(Vec::new()));
            return;
        };
        let Some(uti_image) = (unsafe { apple_helpers::nsstring_from_str("public.image") }) else {
            finish_once(&on_done, Some(Vec::new()));
            return;
        };

        spawn_sweep_staging_dir();
        on_progress(NativeMediaProgress {
            completed: 0,
            total: count,
            current_name: String::new(),
            fraction: 0.02,
        });

        let batch_id = NEXT_PICKER_ID.fetch_add(1, Ordering::Relaxed);
        let completed_atomic = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let done_flag = Arc::new(AtomicBool::new(false));
        let state = Arc::new(Mutex::new(ReadingState {
            items: vec![None; count],
            left: count,
            completed: completed_atomic.clone(),
            done_flag: done_flag.clone(),
            progress_batch_id: batch_id,
            on_done: on_done.clone(),
        }));
        let budget = Arc::new(BatchMemoryBudget::new(MAX_BATCH_MEMORY_BYTES));
        let mut progress_entries: Vec<(String, Retained<AnyObject>)> = Vec::new();

        for index in 0..count {
            let result: Option<Retained<AnyObject>> =
                unsafe { msg_send![results, objectAtIndex: index] };
            let Some(result) = result else {
                complete_slot(
                    &state,
                    index,
                    Some(NativePickedMedia::Failed {
                        name: format!("media-{}.jpg", index + 1),
                        reason: "missing picker result".into(),
                    }),
                );
                continue;
            };
            let provider: Option<Retained<AnyObject>> =
                unsafe { msg_send![&*result, itemProvider] };
            let Some(provider) = provider else {
                complete_slot(
                    &state,
                    index,
                    Some(NativePickedMedia::Failed {
                        name: format!("media-{}.jpg", index + 1),
                        reason: "missing item provider".into(),
                    }),
                );
                continue;
            };
            let suggested_obj: Option<Retained<AnyObject>> =
                unsafe { msg_send![&*provider, suggestedName] };
            let suggested = suggested_obj
                .as_deref()
                .and_then(|o| unsafe { nsstring_to_rust(o) })
                .unwrap_or_default();

            let is_movie: Bool =
                unsafe { msg_send![&*provider, hasItemConformingToTypeIdentifier: &*uti_movie] };
            let is_image: Bool = if is_movie.as_bool() {
                Bool::NO
            } else {
                unsafe { msg_send![&*provider, hasItemConformingToTypeIdentifier: &*uti_image] }
            };
            let target_uti: Option<Retained<AnyObject>> = if is_movie.as_bool() {
                Some(uti_movie.clone())
            } else if is_image.as_bool() {
                Some(uti_image.clone())
            } else {
                let ids: Option<Retained<AnyObject>> =
                    unsafe { msg_send![&*provider, registeredTypeIdentifiers] };
                ids.and_then(|arr| {
                    let n: usize = unsafe { msg_send![&*arr, count] };
                    (n > 0)
                        .then(|| unsafe { msg_send![&*arr, objectAtIndex: 0usize] })
                        .flatten()
                })
            };
            let Some(target_uti) = target_uti else {
                complete_slot(
                    &state,
                    index,
                    Some(NativePickedMedia::Failed {
                        name: compose_filename(&suggested, "", is_movie.as_bool()),
                        reason: "unsupported media type".into(),
                    }),
                );
                continue;
            };

            let is_video = is_movie.as_bool();
            let display_name = compose_filename(&suggested, "", is_video);
            let slot_state = state.clone();
            let slot_budget = budget.clone();
            let slot_prog = on_progress.clone();
            let called = Arc::new(Mutex::new(false));
            let handler = RcBlock::new(move |url: *mut AnyObject, err: *mut AnyObject| {
                {
                    let mut guard = called.lock().unwrap_or_else(|e| e.into_inner());
                    if *guard {
                        return;
                    }
                    *guard = true;
                }
                if let Some(err_obj) = unsafe { err.as_ref() } {
                    let msg = unsafe { describe_nserror(err_obj) };
                    eprintln!(
                        "[oarchat-nshm] PHPicker loadFileRepresentationForTypeIdentifier failed for item #{index}: {msg}"
                    );
                    complete_slot(
                        &slot_state,
                        index,
                        Some(NativePickedMedia::Failed {
                            name: compose_filename(&suggested, "", is_video),
                            reason: msg,
                        }),
                    );
                    return;
                }
                let picked = match unsafe { url.as_ref() } {
                    Some(url_obj) => {
                        let path_obj: Option<Retained<AnyObject>> =
                            unsafe { msg_send![url_obj, path] };
                        match path_obj
                            .as_deref()
                            .and_then(|o| unsafe { nsstring_to_rust(o) })
                        {
                            Some(path) => {
                                let name = compose_filename(&suggested, &path, is_video);
                                let mime = default_mime_for(&path, is_video);
                                if options.stage_to_disk {
                                    let ext = Path::new(&name)
                                        .extension()
                                        .and_then(|s| s.to_str())
                                        .unwrap_or(if is_video { "mov" } else { "jpg" });
                                    match copy_file_to_staging_bounded(
                                        Path::new(&path),
                                        ext,
                                        options.max_bytes,
                                    ) {
                                        Ok(Ok((staged_path, size_bytes))) => {
                                            let (width, height, duration_secs) = if is_video {
                                                (None, None, probe_video_duration(&staged_path))
                                            } else {
                                                let (w, h) = probe_image_dimensions(&staged_path);
                                                (w, h, None)
                                            };
                                            Some(NativePickedMedia::StagedFile {
                                                path: staged_path,
                                                name,
                                                mime,
                                                size_bytes,
                                                is_video,
                                                width,
                                                height,
                                                duration_secs,
                                            })
                                        }
                                        Ok(Err(oversized)) => Some(NativePickedMedia::TooLarge {
                                            name,
                                            size: oversized,
                                        }),
                                        Err(io_err) => Some(NativePickedMedia::Failed {
                                            name,
                                            reason: io_err.to_string(),
                                        }),
                                    }
                                } else {
                                    match read_picked_file_bounded(
                                        Path::new(&path),
                                        name.clone(),
                                        mime,
                                        options.max_bytes,
                                        &slot_budget,
                                    ) {
                                        Ok(item) => Some(item),
                                        Err(io_err) => Some(NativePickedMedia::Failed {
                                            name,
                                            reason: io_err.to_string(),
                                        }),
                                    }
                                }
                            }
                            None => Some(NativePickedMedia::Failed {
                                name: compose_filename(&suggested, "", is_video),
                                reason: "picker returned URL without file path".into(),
                            }),
                        }
                    }
                    None => Some(NativePickedMedia::Failed {
                        name: compose_filename(&suggested, "", is_video),
                        reason: "picker returned nil URL".into(),
                    }),
                };
                let done_n = slot_state
                    .lock()
                    .ok()
                    .map(|g| g.completed.fetch_add(1, Ordering::AcqRel) + 1)
                    .unwrap_or(1);
                slot_prog(NativeMediaProgress {
                    completed: done_n.min(count),
                    total: count,
                    current_name: compose_filename(&suggested, "", is_video),
                    fraction: (done_n as f32 / count as f32).clamp(0.0, 1.0),
                });
                complete_slot(&slot_state, index, picked);
            });
            let progress_obj: Option<Retained<AnyObject>> = unsafe {
                msg_send![
                    &*provider,
                    loadFileRepresentationForTypeIdentifier: &*target_uti,
                    completionHandler: &*handler
                ]
            };
            if let Some(p) = progress_obj {
                progress_entries.push((display_name, p));
            }
        }

        if !done_flag.load(Ordering::Acquire) {
            ACTIVE_PROGRESS.with_borrow_mut(|batches| {
                batches.push(ProgressBatch {
                    id: batch_id,
                    total: count,
                    entries: progress_entries,
                    completed: completed_atomic,
                    done: done_flag.clone(),
                    on_progress,
                });
            });
            spawn_progress_poller(batch_id, done_flag);
        }
    }

    fn complete_slot(
        state: &Arc<Mutex<ReadingState>>,
        index: usize,
        item: Option<NativePickedMedia>,
    ) {
        let finished = {
            let mut guard = state.lock().unwrap_or_else(|e| e.into_inner());
            if index < guard.items.len() {
                guard.items[index] = item;
            }
            guard.left = guard.left.saturating_sub(1);
            if guard.left == 0 {
                guard.done_flag.store(true, Ordering::Release);
                let bid = guard.progress_batch_id;
                dispatch2::DispatchQueue::main().exec_async(move || {
                    ACTIVE_PROGRESS.with_borrow_mut(|batches| batches.retain(|x| x.id != bid));
                });
                let items: Vec<NativePickedMedia> = guard.items.drain(..).flatten().collect();
                Some((guard.on_done.clone(), items))
            } else {
                None
            }
        };
        if let Some((cb, items)) = finished {
            finish_once(&cb, Some(items));
        }
    }

    define_class!(
        #[unsafe(super(NSObject))]
        #[thread_kind = MainThreadOnly]
        #[ivars = DelegateIvars]
        struct MediaPickerDelegate;

        unsafe impl NSObjectProtocol for MediaPickerDelegate {}

        impl MediaPickerDelegate {
            #[unsafe(method(picker:didFinishPicking:))]
            fn did_finish(&self, _picker: &AnyObject, results: &AnyObject) {
                let ivars = self.ivars();
                if ivars.dismissed.replace(true) {
                    return;
                }
                // Gate `on_done` behind BOTH item loading and UIKit's dismissal completion so
                // `NativePickerGuard` stays held until the 350ms dismissal animation ends and
                // follow-up sheets (`MediaStaging`, `UIDocumentPicker`, etc.) never collide.
                let gate: Arc<Mutex<DismissalResultGate<Option<Vec<NativePickedMedia>>>>> =
                    Arc::new(Mutex::new(DismissalResultGate::new()));
                let real_done = ivars.on_done.clone();
                let gate_on_dismiss = gate.clone();
                let done_on_dismiss = real_done.clone();
                let on_dismissed: Arc<Mutex<Option<Box<dyn FnOnce() + Send + 'static>>>> =
                    Arc::new(Mutex::new(Some(Box::new(move || {
                        let ready = gate_on_dismiss
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .mark_dismissed();
                        if let Some(res) = ready {
                            finish_once(&done_on_dismiss, res);
                        }
                    }))));
                let gated_done: DoneCallback = Arc::new(Mutex::new(Some(Box::new(move |res| {
                    let ready = gate
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .set_result(res);
                    if let Some(res) = ready {
                        finish_once(&real_done, res);
                    }
                }))));
                dismiss_picker_entry_safely(ivars.id, false, 4, on_dismissed);
                read_results(
                    results,
                    ivars.options,
                    ivars.on_progress.clone(),
                    gated_done,
                );
            }

            #[unsafe(method(presentationControllerDidDismiss:))]
            fn did_dismiss(&self, _controller: &AnyObject) {
                let ivars = self.ivars();
                if ivars.dismissed.replace(true) {
                    return;
                }
                finish_shown_picker_cleanup(ivars.id);
                finish_once(&ivars.on_done, Some(Vec::new()));
            }
        }
    );

    define_class!(
        #[unsafe(super(NSObject))]
        #[thread_kind = MainThreadOnly]
        #[ivars = CameraDelegateIvars]
        struct CameraPickerDelegate;

        unsafe impl NSObjectProtocol for CameraPickerDelegate {}

        impl CameraPickerDelegate {
            #[unsafe(method(imagePickerController:didFinishPickingMediaWithInfo:))]
            fn did_finish_camera(&self, _picker: &AnyObject, info: &AnyObject) {
                let ivars = self.ivars();
                if ivars.dismissed.replace(true) {
                    return;
                }
                let gate: Arc<Mutex<DismissalResultGate<NativeCameraOutcome>>> =
                    Arc::new(Mutex::new(DismissalResultGate::new()));
                let real_done = ivars.on_done.clone();
                let gate_on_dismiss = gate.clone();
                let done_on_dismiss = real_done.clone();
                let on_dismissed: Arc<Mutex<Option<Box<dyn FnOnce() + Send + 'static>>>> =
                    Arc::new(Mutex::new(Some(Box::new(move || {
                        let ready = gate_on_dismiss
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .mark_dismissed();
                        if let Some(outcome) = ready {
                            finish_camera_once(&done_on_dismiss, outcome);
                        }
                    }))));
                let gated_done: CameraDoneCallback =
                    Arc::new(Mutex::new(Some(Box::new(move |outcome| {
                        let ready = gate
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .set_result(outcome);
                        if let Some(outcome) = ready {
                            finish_camera_once(&real_done, outcome);
                        }
                    }))));
                dismiss_picker_entry_safely(ivars.id, true, 4, on_dismissed);
                let max_bytes = ivars.max_bytes;
                handle_camera_info(info, max_bytes, gated_done);
            }

            #[unsafe(method(imagePickerControllerDidCancel:))]
            fn did_cancel_camera(&self, _picker: &AnyObject) {
                let ivars = self.ivars();
                if ivars.dismissed.replace(true) {
                    return;
                }
                let cb = ivars.on_done.clone();
                let on_dismissed: Arc<Mutex<Option<Box<dyn FnOnce() + Send + 'static>>>> =
                    Arc::new(Mutex::new(Some(Box::new(move || {
                        finish_camera_once(&cb, NativeCameraOutcome::Cancelled);
                    }))));
                dismiss_picker_entry_safely(ivars.id, true, 4, on_dismissed);
            }
        }
    );

    fn handle_camera_info(info: &AnyObject, max_bytes: u64, on_done: CameraDoneCallback) {
        spawn_sweep_staging_dir();
        unsafe {
            let key_type = apple_helpers::nsstring_from_str("UIImagePickerControllerMediaType");
            let media_type = key_type
                .and_then(|k| {
                    let obj: Option<Retained<AnyObject>> = msg_send![info, objectForKey: &*k];
                    obj
                })
                .and_then(|o| nsstring_to_rust(&o))
                .unwrap_or_default();

            if media_type.contains("movie") || media_type.contains("video") {
                let key_url = apple_helpers::nsstring_from_str("UIImagePickerControllerMediaURL");
                let src_path = key_url
                    .and_then(|k| {
                        let u: Option<Retained<AnyObject>> = msg_send![info, objectForKey: &*k];
                        u
                    })
                    .and_then(|u| {
                        let p: Option<Retained<AnyObject>> = msg_send![&*u, path];
                        p
                    })
                    .and_then(|p| nsstring_to_rust(&p));
                let Some(src_path) = src_path else {
                    finish_camera_once(
                        &on_done,
                        NativeCameraOutcome::Unavailable("captured video missing URL".into()),
                    );
                    return;
                };
                let on_done_bg = on_done.clone();
                if let Err(err) = std::thread::Builder::new()
                    .name("oarchat-ios-cam-vid".into())
                    .spawn(move || {
                        let name = compose_filename("camera_video", &src_path, true);
                        let mime = default_mime_for(&src_path, true);
                        let ext = Path::new(&name)
                            .extension()
                            .and_then(|s| s.to_str())
                            .unwrap_or("mov");
                        let outcome = match copy_file_to_staging_bounded(
                            Path::new(&src_path),
                            ext,
                            max_bytes,
                        ) {
                            Ok(Ok((staged_path, size_bytes))) => {
                                let duration_secs = probe_video_duration(&staged_path);
                                NativeCameraOutcome::Captured(NativePickedMedia::StagedFile {
                                    path: staged_path,
                                    name,
                                    mime,
                                    size_bytes,
                                    is_video: true,
                                    width: None,
                                    height: None,
                                    duration_secs,
                                })
                            }
                            Ok(Err(size)) => {
                                NativeCameraOutcome::Captured(NativePickedMedia::TooLarge {
                                    name,
                                    size,
                                })
                            }
                            Err(e) => NativeCameraOutcome::Captured(NativePickedMedia::Failed {
                                name,
                                reason: e.to_string(),
                            }),
                        };
                        finish_camera_once(&on_done_bg, outcome);
                    })
                {
                    finish_camera_once(
                        &on_done,
                        NativeCameraOutcome::Unavailable(format!(
                            "failed to spawn video worker thread: {err}"
                        )),
                    );
                }
                return;
            }

            // Photo path: move the immutable retained `UIImage` to a background thread so
            // 48MP `UIImageJPEGRepresentation` encoding never hitches camera dismissal on main.
            let key_img = apple_helpers::nsstring_from_str("UIImagePickerControllerOriginalImage");
            let img_obj: Option<Retained<AnyObject>> =
                key_img.and_then(|k| msg_send![info, objectForKey: &*k]);
            let Some(img_obj) = img_obj else {
                finish_camera_once(
                    &on_done,
                    NativeCameraOutcome::Unavailable("captured photo missing image".into()),
                );
                return;
            };
            struct SendRetainedImage(*mut AnyObject);
            // SAFETY: Apple documents `UIImage` as immutable and `UIImageJPEGRepresentation`
            // as safe to invoke from background threads on iOS 4+. Ownership of the +1 retain
            // transfers exclusively to the worker thread and is released inside `Drop`.
            unsafe impl Send for SendRetainedImage {}
            impl Drop for SendRetainedImage {
                fn drop(&mut self) {
                    if !self.0.is_null() {
                        autoreleasepool(|_| {
                            let _ = unsafe { Retained::<AnyObject>::from_raw(self.0) };
                        });
                    }
                }
            }
            let send_img = SendRetainedImage(Retained::into_raw(img_obj));
            let on_done_bg = on_done.clone();
            if let Err(err) = std::thread::Builder::new()
                .name("oarchat-ios-cam-img".into())
                .spawn(move || {
                    let outcome = autoreleasepool(|_| {
                        let bytes_opt: Option<Vec<u8>> = {
                            let data_ptr = UIImageJPEGRepresentation(send_img.0.cast_const(), 0.90);
                            if data_ptr.is_null() {
                                None
                            } else {
                                let data_obj = &*data_ptr;
                                let len: usize = msg_send![data_obj, length];
                                let ptr: *const u8 = msg_send![data_obj, bytes];
                                if len == 0 || ptr.is_null() {
                                    None
                                } else {
                                    Some(std::slice::from_raw_parts(ptr, len).to_vec())
                                }
                            }
                        };
                        drop(send_img);
                        let Some(bytes) = bytes_opt else {
                            return NativeCameraOutcome::Unavailable(
                                "failed to encode captured photo".into(),
                            );
                        };
                        let name = format!(
                            "photo_{}.jpg",
                            &uuid::Uuid::new_v4().simple().to_string()[..8]
                        );
                        if bytes.len() as u64 > max_bytes {
                            return NativeCameraOutcome::Captured(NativePickedMedia::TooLarge {
                                name,
                                size: bytes.len() as u64,
                            });
                        }
                        match allocate_staging_path("jpg").and_then(|p| {
                            let mut f = create_private_file(&p)?;
                            f.write_all(&bytes)?;
                            f.flush()?;
                            Ok(p)
                        }) {
                            Ok(staged_path) => {
                                let (width, height) = probe_image_dimensions(&staged_path);
                                NativeCameraOutcome::Captured(NativePickedMedia::StagedFile {
                                    path: staged_path,
                                    name,
                                    mime: "image/jpeg".into(),
                                    size_bytes: bytes.len() as u64,
                                    is_video: false,
                                    width,
                                    height,
                                    duration_secs: None,
                                })
                            }
                            Err(e) => NativeCameraOutcome::Captured(NativePickedMedia::Failed {
                                name,
                                reason: e.to_string(),
                            }),
                        }
                    });
                    finish_camera_once(&on_done_bg, outcome);
                })
            {
                finish_camera_once(
                    &on_done,
                    NativeCameraOutcome::Unavailable(format!(
                        "failed to spawn photo worker thread: {err}"
                    )),
                );
            }
        }
    }

    pub(super) fn present_photos_and_videos_picker(
        options: NativeMediaPickerOptions,
        on_progress: ProgressCallback,
        on_done: DoneCallback,
    ) {
        if MainThreadMarker::new().is_none() {
            finish_once(&on_done, Some(Vec::new()));
            return;
        }
        if AnyClass::get(c"PHPickerConfiguration").is_none()
            || AnyClass::get(c"PHPickerFilter").is_none()
            || AnyClass::get(c"PHPickerViewController").is_none()
            || AnyClass::get(c"NSMutableArray").is_none()
        {
            // PhotosUI genuinely unavailable -> allow caller fallback to generic file picker.
            finish_once(&on_done, None);
            return;
        }
        // Reap any already-detached picker before acquiring the single-flight lock (both run
        // synchronously on the main queue). Never return `None` when busy (`None` triggers
        // `nsh_core::prelude::pick_files` fallback!).
        reap_detached_entries_on_main();
        if crate::auth_session::is_ios_auth_session_active()
            || super::EXTERNAL_PICKER_IN_FLIGHT.load(Ordering::Acquire)
            || NATIVE_PICKER_PRESENTATION_LOCK
                .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                .is_err()
        {
            finish_once(&on_done, Some(Vec::new()));
            return;
        }
        present_photos_and_videos_picker_locked(options, 3, on_progress, on_done);
    }

    fn present_photos_and_videos_picker_locked(
        options: NativeMediaPickerOptions,
        retries_left: u8,
        on_progress: ProgressCallback,
        on_done: DoneCallback,
    ) {
        let Some(mtm) = MainThreadMarker::new() else {
            NATIVE_PICKER_PRESENTATION_LOCK.store(false, Ordering::Release);
            finish_once(&on_done, Some(Vec::new()));
            return;
        };
        let (Some(config_cls), Some(filter_cls), Some(picker_cls), Some(arr_cls)) = (
            AnyClass::get(c"PHPickerConfiguration"),
            AnyClass::get(c"PHPickerFilter"),
            AnyClass::get(c"PHPickerViewController"),
            AnyClass::get(c"NSMutableArray"),
        ) else {
            NATIVE_PICKER_PRESENTATION_LOCK.store(false, Ordering::Release);
            finish_once(&on_done, None);
            return;
        };

        let top_vc = match unsafe { ios_impl::root_vc_for_presentation_raw() } {
            ios_impl::RootPresentationTarget::Ready(vc) => vc,
            ios_impl::RootPresentationTarget::Busy if retries_left > 0 => {
                let when = dispatch2::DispatchTime::NOW.time(220_000_000);
                let _ = dispatch2::DispatchQueue::main().after(when, move || {
                    present_photos_and_videos_picker_locked(
                        options,
                        retries_left - 1,
                        on_progress,
                        on_done,
                    );
                });
                return;
            }
            ios_impl::RootPresentationTarget::Busy
            | ios_impl::RootPresentationTarget::Unavailable => {
                NATIVE_PICKER_PRESENTATION_LOCK.store(false, Ordering::Release);
                finish_once(&on_done, Some(Vec::new()));
                return;
            }
        };

        unsafe {
            let config: Retained<AnyObject> = msg_send![config_cls, new];
            let _: () = msg_send![&*config, setSelectionLimit: options.limit as isize];
            let img_filter: Retained<AnyObject> = msg_send![filter_cls, imagesFilter];
            if options.images_only {
                let _: () = msg_send![&*config, setFilter: &*img_filter];
            } else {
                let vid_filter: Retained<AnyObject> = msg_send![filter_cls, videosFilter];
                let subfilters: Retained<AnyObject> = msg_send![arr_cls, arrayWithCapacity: 2usize];
                let _: () = msg_send![&*subfilters, addObject: &*img_filter];
                let _: () = msg_send![&*subfilters, addObject: &*vid_filter];
                let combined: Retained<AnyObject> =
                    msg_send![filter_cls, anyFilterMatchingSubfilters: &*subfilters];
                let _: () = msg_send![&*config, setFilter: &*combined];
            }
            // PHPickerConfigurationAssetRepresentationModeCompatible = 2:
            // delivers browser/cross-platform compatible JPEG/H.264 representations.
            let _: () = msg_send![&*config, setPreferredAssetRepresentationMode: 2isize];
            if options.limit > 1 {
                let ordered: Bool =
                    msg_send![&*config, respondsToSelector: objc2::sel!(setSelection:)];
                if ordered.as_bool() {
                    let _: () = msg_send![&*config, setSelection: 1isize];
                }
            }

            let alloc: Allocated<AnyObject> = msg_send![picker_cls, alloc];
            let picker: Option<Retained<AnyObject>> =
                msg_send![alloc, initWithConfiguration: &*config];
            let Some(picker) = picker else {
                NATIVE_PICKER_PRESENTATION_LOCK.store(false, Ordering::Release);
                finish_once(&on_done, Some(Vec::new()));
                return;
            };

            // Sync iOS PHPicker light/dark appearance with OarChat's active theme
            // (0 = Unspecified/System, 1 = Light, 2 = Dark).
            let ui_style: isize = match options.is_dark {
                Some(true) => 2,
                Some(false) => 1,
                None => 0,
            };
            let _: () = msg_send![&*picker, setOverrideUserInterfaceStyle: ui_style];

            let id = NEXT_PICKER_ID.fetch_add(1, Ordering::Relaxed);
            let delegate = MediaPickerDelegate::alloc(mtm).set_ivars(DelegateIvars {
                id,
                dismissed: Cell::new(false),
                options,
                on_progress,
                on_done: on_done.clone(),
            });
            let delegate: Retained<MediaPickerDelegate> = msg_send![super(delegate), init];
            let _: () = msg_send![&*picker, setDelegate: &*delegate];
            let installed = attach_sheet_delegate_if_empty(&picker, &delegate);

            SHOWN_PICKERS.with_borrow_mut(|shown| {
                shown.push(ShownPickerEntry {
                    id,
                    picker: picker.clone(),
                    delegate,
                    installed_sheet_delegate: Cell::new(installed),
                });
            });
            // Re-verify sheet presentation delegate once presentation finishes in case iOS
            // adapted/re-allocated `presentationController` during the transition, without
            // clobbering any system-owned delegate.
            let presented = RcBlock::new(move || {
                SHOWN_PICKERS.with_borrow(|shown| {
                    if let Some(entry) = shown.iter().find(|e| e.id == id)
                        && !entry.installed_sheet_delegate.get()
                    {
                        let attached =
                            attach_sheet_delegate_if_empty(&entry.picker, &entry.delegate);
                        if attached {
                            entry.installed_sheet_delegate.set(true);
                        }
                    }
                });
            });
            let _: () = msg_send![
                &*top_vc,
                presentViewController: &*picker,
                animated: Bool::YES,
                completion: &*presented
            ];
        }
    }

    pub(super) fn present_camera_picker(
        mode: NativeCameraMode,
        max_bytes: u64,
        is_dark: Option<bool>,
        on_done: CameraDoneCallback,
    ) {
        if MainThreadMarker::new().is_none() {
            finish_camera_once(
                &on_done,
                NativeCameraOutcome::Unavailable("camera must launch on main thread".into()),
            );
            return;
        }
        unsafe {
            let Some(picker_cls) = AnyClass::get(c"UIImagePickerController") else {
                finish_camera_once(
                    &on_done,
                    NativeCameraOutcome::Unavailable("UIImagePickerController unavailable".into()),
                );
                return;
            };
            // UIImagePickerControllerSourceTypeCamera = 1
            let avail: Bool = msg_send![picker_cls, isSourceTypeAvailable: 1isize];
            if !avail.as_bool() {
                finish_camera_once(
                    &on_done,
                    NativeCameraOutcome::Unavailable(
                        "camera hardware is not available on this device".into(),
                    ),
                );
                return;
            }

            if let (Some(av_cls), Some(video_type)) = (
                AnyClass::get(c"AVCaptureDevice"),
                apple_helpers::nsstring_from_str("vide"),
            ) {
                // AVAuthorizationStatus: 0=NotDetermined, 1=Restricted, 2=Denied, 3=Authorized
                let status: isize =
                    msg_send![av_cls, authorizationStatusForMediaType: &*video_type];
                if status == 1 || status == 2 {
                    finish_camera_once(&on_done, NativeCameraOutcome::PermissionDenied);
                    return;
                }
                if status == 0 {
                    let cb_clone = on_done.clone();
                    let handler = RcBlock::new(move |granted: Bool| {
                        let cb_inner = cb_clone.clone();
                        dispatch2::DispatchQueue::main().exec_async(move || {
                            if granted.as_bool() {
                                present_camera_picker(mode, max_bytes, is_dark, cb_inner);
                            } else {
                                finish_camera_once(
                                    &cb_inner,
                                    NativeCameraOutcome::PermissionDenied,
                                );
                            }
                        });
                    });
                    let _: () = msg_send![
                        av_cls,
                        requestAccessForMediaType: &*video_type,
                        completionHandler: &*handler
                    ];
                    return;
                }
            }

            reap_detached_entries_on_main();
            if crate::auth_session::is_ios_auth_session_active()
                || super::EXTERNAL_PICKER_IN_FLIGHT.load(Ordering::Acquire)
                || NATIVE_PICKER_PRESENTATION_LOCK
                    .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                    .is_err()
            {
                finish_camera_once(&on_done, NativeCameraOutcome::Cancelled);
                return;
            }
            present_camera_picker_locked(mode, max_bytes, is_dark, 3, on_done);
        }
    }

    fn present_camera_picker_locked(
        mode: NativeCameraMode,
        max_bytes: u64,
        is_dark: Option<bool>,
        retries_left: u8,
        on_done: CameraDoneCallback,
    ) {
        let Some(mtm) = MainThreadMarker::new() else {
            NATIVE_PICKER_PRESENTATION_LOCK.store(false, Ordering::Release);
            finish_camera_once(
                &on_done,
                NativeCameraOutcome::Unavailable("camera must launch on main thread".into()),
            );
            return;
        };
        unsafe {
            let Some(picker_cls) = AnyClass::get(c"UIImagePickerController") else {
                NATIVE_PICKER_PRESENTATION_LOCK.store(false, Ordering::Release);
                finish_camera_once(
                    &on_done,
                    NativeCameraOutcome::Unavailable("UIImagePickerController unavailable".into()),
                );
                return;
            };
            let top_vc = match ios_impl::root_vc_for_presentation_raw() {
                ios_impl::RootPresentationTarget::Ready(vc) => vc,
                ios_impl::RootPresentationTarget::Busy if retries_left > 0 => {
                    let when = dispatch2::DispatchTime::NOW.time(220_000_000);
                    let _ = dispatch2::DispatchQueue::main().after(when, move || {
                        present_camera_picker_locked(
                            mode,
                            max_bytes,
                            is_dark,
                            retries_left - 1,
                            on_done,
                        );
                    });
                    return;
                }
                ios_impl::RootPresentationTarget::Busy => {
                    NATIVE_PICKER_PRESENTATION_LOCK.store(false, Ordering::Release);
                    finish_camera_once(&on_done, NativeCameraOutcome::Cancelled);
                    return;
                }
                ios_impl::RootPresentationTarget::Unavailable => {
                    NATIVE_PICKER_PRESENTATION_LOCK.store(false, Ordering::Release);
                    finish_camera_once(
                        &on_done,
                        NativeCameraOutcome::Unavailable("no presenting view controller".into()),
                    );
                    return;
                }
            };

            let picker: Retained<AnyObject> = msg_send![picker_cls, new];
            let _: () = msg_send![&*picker, setSourceType: 1isize];
            let ui_style: isize = match is_dark {
                Some(true) => 2,
                Some(false) => 1,
                None => 0,
            };
            let _: () = msg_send![&*picker, setOverrideUserInterfaceStyle: ui_style];

            if let (Some(arr_cls), Some(uti_img), Some(uti_mov)) = (
                AnyClass::get(c"NSMutableArray"),
                apple_helpers::nsstring_from_str("public.image"),
                apple_helpers::nsstring_from_str("public.movie"),
            ) {
                let avail_types: Option<Retained<AnyObject>> =
                    msg_send![picker_cls, availableMediaTypesForSourceType: 1isize];
                let has_img = avail_types.as_ref().is_some_and(|arr| {
                    let ok: Bool = msg_send![&**arr, containsObject: &*uti_img];
                    ok.as_bool()
                });
                let has_mov = avail_types.as_ref().is_some_and(|arr| {
                    let ok: Bool = msg_send![&**arr, containsObject: &*uti_mov];
                    ok.as_bool()
                });
                if matches!(mode, NativeCameraMode::Video) && !has_mov {
                    NATIVE_PICKER_PRESENTATION_LOCK.store(false, Ordering::Release);
                    finish_camera_once(
                        &on_done,
                        NativeCameraOutcome::Unavailable(
                            "video capture is not supported by this device camera".into(),
                        ),
                    );
                    return;
                }
                if matches!(mode, NativeCameraMode::Photo) && !has_img {
                    NATIVE_PICKER_PRESENTATION_LOCK.store(false, Ordering::Release);
                    finish_camera_once(
                        &on_done,
                        NativeCameraOutcome::Unavailable(
                            "photo capture is not supported by this device camera".into(),
                        ),
                    );
                    return;
                }
                let media_types: Retained<AnyObject> =
                    msg_send![arr_cls, arrayWithCapacity: 2usize];
                if has_img {
                    let _: () = msg_send![&*media_types, addObject: &*uti_img];
                }
                if has_mov {
                    let _: () = msg_send![&*media_types, addObject: &*uti_mov];
                }
                let _: () = msg_send![&*picker, setMediaTypes: &*media_types];
                // UIImagePickerControllerCameraCaptureMode: 0=Photo, 1=Video
                let capture_mode: isize = match mode {
                    NativeCameraMode::Photo => 0,
                    NativeCameraMode::Video => 1,
                };
                let _: () = msg_send![&*picker, setCameraCaptureMode: capture_mode];
                if has_mov {
                    let _: () = msg_send![&*picker, setVideoMaximumDuration: 300.0f64];
                }
            }

            let id = NEXT_PICKER_ID.fetch_add(1, Ordering::Relaxed);
            let delegate = CameraPickerDelegate::alloc(mtm).set_ivars(CameraDelegateIvars {
                id,
                dismissed: Cell::new(false),
                max_bytes,
                on_done: on_done.clone(),
            });
            let delegate: Retained<CameraPickerDelegate> = msg_send![super(delegate), init];
            let _: () = msg_send![&*picker, setDelegate: &*delegate];

            SHOWN_CAMERAS.with_borrow_mut(|shown| {
                shown.push(ShownCameraEntry {
                    id,
                    picker: picker.clone(),
                    delegate,
                });
            });
            let nil_completion: *const AnyObject = std::ptr::null();
            let _: () = msg_send![
                &*top_vc,
                presentViewController: &*picker,
                animated: Bool::YES,
                completion: nil_completion
            ];
        }
    }

    #[allow(dead_code)]
    fn _ensure_cstring_used() {
        let _ = CString::new("ok");
    }
}

#[cfg(target_os = "android")]
mod android_picker {
    use super::media_helpers::{
        BatchMemoryBudget, MAX_BATCH_MEMORY_BYTES, allocate_staging_path, compose_filename,
        create_private_file, default_mime_for, is_video_mime_or_name, read_picked_file_bounded,
        replace_extension, sweep_staging_dir,
    };
    use super::{
        NativeCameraMode, NativeCameraOutcome, NativeMediaPickerOptions, NativeMediaProgress,
        NativePickedMedia,
    };
    use jni::{
        JNIEnv,
        objects::{GlobalRef, JByteArray, JObject, JString, JValue},
    };
    use nsh::activity;
    use std::future::Future;
    use std::io::Write as _;
    use std::mem::ManuallyDrop;
    use std::path::{Path, PathBuf};
    use std::pin::pin;
    use std::sync::Arc;
    use std::task::{Context, Poll, Wake, Waker};
    use std::thread::Thread;

    type ProgressCallback = Arc<dyn Fn(NativeMediaProgress) + Send + Sync>;

    struct ThreadWaker(Thread);
    impl Wake for ThreadWaker {
        fn wake(self: Arc<Self>) {
            self.0.unpark();
        }
        fn wake_by_ref(self: &Arc<Self>) {
            self.0.unpark();
        }
    }

    fn block_on<F: Future>(fut: F) -> F::Output {
        let waker = Waker::from(Arc::new(ThreadWaker(std::thread::current())));
        let mut cx = Context::from_waker(&waker);
        let mut fut = pin!(fut);
        loop {
            match fut.as_mut().poll(&mut cx) {
                Poll::Ready(out) => return out,
                Poll::Pending => std::thread::park(),
            }
        }
    }

    fn with_android_ctx<T>(
        f: impl for<'local> FnOnce(&mut JNIEnv<'local>, &JObject<'local>) -> Result<T, String>,
    ) -> Result<T, String> {
        let ctx = ndk_context::android_context();
        if ctx.vm().is_null() || ctx.context().is_null() {
            return Err("Android ndk_context is not initialized".into());
        }
        let vm = unsafe { jni::JavaVM::from_raw(ctx.vm().cast()) }
            .map_err(|e| format!("JavaVM::from_raw failed: {e}"))?;
        let mut env = vm
            .attach_current_thread()
            .map_err(|e| format!("JNI attach_current_thread failed: {e}"))?;
        let res = env
            .with_local_frame(96, |env| -> jni::errors::Result<Result<T, String>> {
                let app_ctx = ManuallyDrop::new(unsafe { JObject::from_raw(ctx.context().cast()) });
                let out = f(env, &app_ctx);
                if env.exception_check().unwrap_or(false) {
                    let _ = env.exception_clear();
                }
                Ok(out)
            })
            .map_err(|e| format!("JNI with_local_frame failed: {e}"))?;
        if env.exception_check().unwrap_or(false) {
            let _ = env.exception_clear();
        }
        res
    }

    fn clear_exc(env: &mut JNIEnv<'_>) -> bool {
        if env.exception_check().unwrap_or(false) {
            let _ = env.exception_clear();
            true
        } else {
            false
        }
    }

    pub(crate) fn android_cache_dir() -> Option<PathBuf> {
        with_android_ctx(|env, app_ctx| {
            let file_obj = env
                .call_method(app_ctx, "getCacheDir", "()Ljava/io/File;", &[])
                .map_err(|e| e.to_string())?
                .l()
                .map_err(|e| e.to_string())?;
            if file_obj.is_null() || clear_exc(env) {
                return Err("getCacheDir returned null".into());
            }
            let path_obj = env
                .call_method(&file_obj, "getAbsolutePath", "()Ljava/lang/String;", &[])
                .map_err(|e| e.to_string())?
                .l()
                .map_err(|e| e.to_string())?;
            if path_obj.is_null() || clear_exc(env) {
                return Err("getAbsolutePath returned null".into());
            }
            let s: String = env
                .get_string(&JString::from(path_obj))
                .map_err(|e| e.to_string())?
                .into();
            Ok(PathBuf::from(s))
        })
        .ok()
    }

    fn supports_system_photo_picker(env: &mut JNIEnv<'_>) -> bool {
        let sdk_int = env
            .get_static_field("android/os/Build$VERSION", "SDK_INT", "I")
            .and_then(|v| v.i())
            .unwrap_or(0);
        if clear_exc(env) {
            return false;
        }
        if sdk_int >= 33 {
            return true;
        }
        if sdk_int >= 30 {
            let ext_ver = env
                .call_static_method(
                    "android/os/ext/SdkExtensions",
                    "getExtensionVersion",
                    "(I)I",
                    &[JValue::Int(30)],
                )
                .and_then(|v| v.i())
                .unwrap_or(0);
            if !clear_exc(env) && ext_ver >= 2 {
                return true;
            }
        }
        false
    }

    fn build_system_photo_picker_intent<'local>(
        env: &mut JNIEnv<'local>,
        limit: u32,
        images_only: bool,
    ) -> Result<JObject<'local>, String> {
        let action = env
            .new_string("android.provider.action.PICK_IMAGES")
            .map_err(|e| e.to_string())?;
        let intent = env
            .new_object(
                "android/content/Intent",
                "(Ljava/lang/String;)V",
                &[JValue::Object(&action)],
            )
            .map_err(|e| e.to_string())?;
        // On `MediaStore.ACTION_PICK_IMAGES`, calling `setType("image/*")` restricts the picker
        // strictly to photos (e.g., avatar upload), while omitting `setType` shows BOTH photos
        // AND videos natively.
        if images_only {
            let img_type = env.new_string("image/*").map_err(|e| e.to_string())?;
            let set_type = env.call_method(
                &intent,
                "setType",
                "(Ljava/lang/String;)Landroid/content/Intent;",
                &[JValue::Object(&img_type)],
            );
            if clear_exc(env) || set_type.is_err() {
                return Err("failed to set image/* type on photo picker intent".into());
            }
        }
        if limit > 1 {
            let sys_max = env
                .call_static_method(
                    "android/provider/MediaStore",
                    "getPickImagesMaxLimit",
                    "()I",
                    &[],
                )
                .and_then(|v| v.i())
                .unwrap_or(100);
            let _ = clear_exc(env);
            let max_sel = (limit as i32).min(sys_max.max(2)).max(2);
            let k_max = env
                .new_string("android.provider.extra.PICK_IMAGES_MAX")
                .map_err(|e| e.to_string())?;
            let _ = env.call_method(
                &intent,
                "putExtra",
                "(Ljava/lang/String;I)Landroid/content/Intent;",
                &[JValue::Object(&k_max), JValue::Int(max_sel)],
            );
            let _ = clear_exc(env);
            let k_order = env
                .new_string("android.provider.extra.PICK_IMAGES_IN_ORDER")
                .map_err(|e| e.to_string())?;
            let _ = env.call_method(
                &intent,
                "putExtra",
                "(Ljava/lang/String;Z)Landroid/content/Intent;",
                &[JValue::Object(&k_order), JValue::Bool(1)],
            );
            let _ = clear_exc(env);
        }
        Ok(intent)
    }

    fn build_get_content_media_intent<'local>(
        env: &mut JNIEnv<'local>,
        limit: u32,
        images_only: bool,
    ) -> Result<JObject<'local>, String> {
        // API 26–29 fallback (or stripped AOSP without Photo Picker):
        // `ACTION_GET_CONTENT` strictly filtered to `image/*` (when `images_only`) or `image/*` + `video/*`.
        let action = env
            .new_string("android.intent.action.GET_CONTENT")
            .map_err(|e| e.to_string())?;
        let intent = env
            .new_object(
                "android/content/Intent",
                "(Ljava/lang/String;)V",
                &[JValue::Object(&action)],
            )
            .map_err(|e| e.to_string())?;
        let cat = env
            .new_string("android.intent.category.OPENABLE")
            .map_err(|e| e.to_string())?;
        let add_cat = env.call_method(
            &intent,
            "addCategory",
            "(Ljava/lang/String;)Landroid/content/Intent;",
            &[JValue::Object(&cat)],
        );
        if clear_exc(env) || add_cat.is_err() {
            return Err("failed to add OPENABLE category to media intent".into());
        }
        if images_only {
            let img_type = env.new_string("image/*").map_err(|e| e.to_string())?;
            let set_type = env.call_method(
                &intent,
                "setType",
                "(Ljava/lang/String;)Landroid/content/Intent;",
                &[JValue::Object(&img_type)],
            );
            if clear_exc(env) || set_type.is_err() {
                return Err("failed to set image/* MIME type on media intent".into());
            }
        } else {
            let all_type = env.new_string("*/*").map_err(|e| e.to_string())?;
            let set_type = env.call_method(
                &intent,
                "setType",
                "(Ljava/lang/String;)Landroid/content/Intent;",
                &[JValue::Object(&all_type)],
            );
            if clear_exc(env) || set_type.is_err() {
                return Err("failed to set MIME type on media intent".into());
            }
            let str_cls = env
                .find_class("java/lang/String")
                .map_err(|e| e.to_string())?;
            let empty = env.new_string("").map_err(|e| e.to_string())?;
            let mime_arr = env
                .new_object_array(2, str_cls, &empty)
                .map_err(|e| e.to_string())?;
            let img_t = env.new_string("image/*").map_err(|e| e.to_string())?;
            let vid_t = env.new_string("video/*").map_err(|e| e.to_string())?;
            let set_0 = env.set_object_array_element(&mime_arr, 0, &img_t);
            if clear_exc(env) || set_0.is_err() {
                return Err("failed to populate MIME_TYPES[0]".into());
            }
            let set_1 = env.set_object_array_element(&mime_arr, 1, &vid_t);
            if clear_exc(env) || set_1.is_err() {
                return Err("failed to populate MIME_TYPES[1]".into());
            }
            let k_mimes = env
                .new_string("android.intent.extra.MIME_TYPES")
                .map_err(|e| e.to_string())?;
            let put_mimes = env.call_method(
                &intent,
                "putExtra",
                "(Ljava/lang/String;[Ljava/lang/String;)Landroid/content/Intent;",
                &[JValue::Object(&k_mimes), JValue::Object(&mime_arr)],
            );
            if clear_exc(env) || put_mimes.is_err() {
                return Err("failed to set MIME_TYPES extra on media intent".into());
            }
        }
        if limit > 1 {
            if let Ok(k_multi) = env.new_string("android.intent.extra.ALLOW_MULTIPLE") {
                let _ = env.call_method(
                    &intent,
                    "putExtra",
                    "(Ljava/lang/String;Z)Landroid/content/Intent;",
                    &[JValue::Object(&k_multi), JValue::Bool(1)],
                );
            }
            let _ = clear_exc(env);
        }
        let _ = clear_exc(env);
        Ok(intent)
    }

    fn extract_result_uris(
        env: &mut JNIEnv<'_>,
        intent: &JObject<'_>,
        limit: usize,
    ) -> Vec<GlobalRef> {
        let mut out = Vec::new();
        let clip_res = env.call_method(intent, "getClipData", "()Landroid/content/ClipData;", &[]);
        let clip_exc = clear_exc(env);
        if !clip_exc
            && let Ok(clip_val) = clip_res
            && let Ok(clip) = clip_val.l()
            && !clip.is_null()
        {
            let count = env
                .call_method(&clip, "getItemCount", "()I", &[])
                .and_then(|v| v.i())
                .unwrap_or(0)
                .max(0) as usize;
            let _ = clear_exc(env);
            for i in 0..count.min(limit) {
                // Dedicated per-iteration local frame prevents local reference table overflow
                // when picking large batches (up to 100 items).
                let maybe_uri = env
                    .with_local_frame(16, |env| -> jni::errors::Result<Option<GlobalRef>> {
                        let item_res = env.call_method(
                            &clip,
                            "getItemAt",
                            "(I)Landroid/content/ClipData$Item;",
                            &[JValue::Int(i as i32)],
                        );
                        if clear_exc(env) {
                            return Ok(None);
                        }
                        if let Ok(item_v) = item_res
                            && let Ok(item) = item_v.l()
                            && !item.is_null()
                        {
                            let uri_res =
                                env.call_method(&item, "getUri", "()Landroid/net/Uri;", &[]);
                            if clear_exc(env) {
                                return Ok(None);
                            }
                            if let Ok(uri_v) = uri_res
                                && let Ok(uri) = uri_v.l()
                                && !uri.is_null()
                                && let Ok(gref) = env.new_global_ref(&uri)
                            {
                                return Ok(Some(gref));
                            }
                        }
                        let _ = clear_exc(env);
                        Ok(None)
                    })
                    .ok()
                    .flatten();
                let _ = clear_exc(env);
                if let Some(gref) = maybe_uri {
                    out.push(gref);
                }
            }
        }
        if out.is_empty() {
            let data_res = env.call_method(intent, "getData", "()Landroid/net/Uri;", &[]);
            let data_exc = clear_exc(env);
            if !data_exc
                && let Ok(data_v) = data_res
                && let Ok(uri) = data_v.l()
                && !uri.is_null()
                && let Ok(gref) = env.new_global_ref(&uri)
            {
                out.push(gref);
            }
        }
        let _ = clear_exc(env);
        out
    }

    fn query_uri_meta(
        env: &mut JNIEnv<'_>,
        resolver: &JObject<'_>,
        uri: &JObject<'_>,
    ) -> (String, String, Option<u64>) {
        let type_res = env.call_method(
            resolver,
            "getType",
            "(Landroid/net/Uri;)Ljava/lang/String;",
            &[JValue::Object(uri)],
        );
        let type_exc = clear_exc(env);
        let mime = if !type_exc {
            type_res
                .ok()
                .and_then(|v| v.l().ok())
                .filter(|o| !o.is_null())
                .and_then(|o| env.get_string(&JString::from(o)).ok().map(String::from))
                .unwrap_or_default()
        } else {
            String::new()
        };
        let _ = clear_exc(env);

        let mut name = String::new();
        let mut size: Option<u64> = None;

        let null_obj = JObject::null();
        let query_res = env.call_method(
            resolver,
            "query",
            "(Landroid/net/Uri;[Ljava/lang/String;Ljava/lang/String;[Ljava/lang/String;Ljava/lang/String;)Landroid/database/Cursor;",
            &[
                JValue::Object(uri),
                JValue::Object(&null_obj),
                JValue::Object(&null_obj),
                JValue::Object(&null_obj),
                JValue::Object(&null_obj),
            ],
        );
        let query_exc = clear_exc(env);
        if !query_exc
            && let Ok(cur_v) = query_res
            && let Ok(cursor) = cur_v.l()
            && !cursor.is_null()
        {
            let moved_res = env.call_method(&cursor, "moveToFirst", "()Z", &[]);
            // Always clear any pending Java exception unconditionally before any subsequent
            // JNI call (including `cursor.close()`) to satisfy ART CheckJNI.
            let moved_exc = clear_exc(env);
            let moved = !moved_exc && moved_res.and_then(|v| v.z()).unwrap_or(false);
            if moved {
                if let Ok(col_name) = env.new_string("_display_name") {
                    let idx_res = env.call_method(
                        &cursor,
                        "getColumnIndex",
                        "(Ljava/lang/String;)I",
                        &[JValue::Object(&col_name)],
                    );
                    let idx = if !clear_exc(env) {
                        idx_res.and_then(|v| v.i()).unwrap_or(-1)
                    } else {
                        -1
                    };
                    if idx >= 0 {
                        let sv_res = env.call_method(
                            &cursor,
                            "getString",
                            "(I)Ljava/lang/String;",
                            &[JValue::Int(idx)],
                        );
                        if !clear_exc(env)
                            && let Ok(sv) = sv_res
                            && let Ok(so) = sv.l()
                            && !so.is_null()
                            && let Ok(s) = env.get_string(&JString::from(so))
                        {
                            name = String::from(s);
                        }
                    }
                    let _ = clear_exc(env);
                }
                if let Ok(col_size) = env.new_string("_size") {
                    let idx_res = env.call_method(
                        &cursor,
                        "getColumnIndex",
                        "(Ljava/lang/String;)I",
                        &[JValue::Object(&col_size)],
                    );
                    let idx = if !clear_exc(env) {
                        idx_res.and_then(|v| v.i()).unwrap_or(-1)
                    } else {
                        -1
                    };
                    if idx >= 0 {
                        let null_res =
                            env.call_method(&cursor, "isNull", "(I)Z", &[JValue::Int(idx)]);
                        let is_null =
                            clear_exc(env) || null_res.and_then(|v| v.z()).unwrap_or(true);
                        if !is_null {
                            let sz_res =
                                env.call_method(&cursor, "getLong", "(I)J", &[JValue::Int(idx)]);
                            if !clear_exc(env)
                                && let Ok(sz) = sz_res.and_then(|v| v.j())
                                && sz > 0
                            {
                                size = Some(sz as u64);
                            }
                        }
                    }
                    let _ = clear_exc(env);
                }
            }
            let _ = clear_exc(env);
            let _ = env.call_method(&cursor, "close", "()V", &[]);
            let _ = clear_exc(env);
        }
        (name, mime, size)
    }

    fn stream_uri_to_staging(
        env: &mut JNIEnv<'_>,
        resolver: &JObject<'_>,
        uri: &JObject<'_>,
        ext_hint: &str,
        max_bytes: u64,
    ) -> Result<Result<(PathBuf, u64, Vec<u8>), u64>, String> {
        let dst_path = allocate_staging_path(ext_hint).map_err(|e| e.to_string())?;
        let mut dst = create_private_file(&dst_path).map_err(|e| e.to_string())?;
        let open_res = env.call_method(
            resolver,
            "openInputStream",
            "(Landroid/net/Uri;)Ljava/io/InputStream;",
            &[JValue::Object(uri)],
        );
        if clear_exc(env) {
            drop(dst);
            let _ = std::fs::remove_file(&dst_path);
            return Err("ContentResolver.openInputStream threw exception".into());
        }
        let stream_obj = match open_res.and_then(|v| v.l()) {
            Ok(obj) if !obj.is_null() => obj,
            Ok(_) => {
                drop(dst);
                let _ = std::fs::remove_file(&dst_path);
                return Err("ContentResolver.openInputStream returned null".into());
            }
            Err(e) => {
                drop(dst);
                let _ = std::fs::remove_file(&dst_path);
                return Err(e.to_string());
            }
        };

        let jbuf: JByteArray<'_> = match env.new_byte_array(64 * 1024) {
            Ok(b) if !clear_exc(env) => b,
            Ok(_) | Err(_) => {
                let _ = clear_exc(env);
                let _ = env.call_method(&stream_obj, "close", "()V", &[]);
                let _ = clear_exc(env);
                drop(dst);
                let _ = std::fs::remove_file(&dst_path);
                return Err("failed to allocate JNI read buffer".into());
            }
        };
        let mut host_buf = vec![0i8; 64 * 1024];
        let mut head = Vec::with_capacity(64);
        let mut total = 0u64;

        let copy_res: Result<Result<u64, u64>, String> = (|| {
            loop {
                let read_res =
                    env.call_method(&stream_obj, "read", "([B)I", &[JValue::Object(&jbuf)]);
                if clear_exc(env) {
                    return Err("InputStream.read threw exception".into());
                }
                let n = read_res
                    .map_err(|e| e.to_string())?
                    .i()
                    .map_err(|e| e.to_string())?;
                if n <= 0 {
                    break;
                }
                let n_usize = n as usize;
                total = total.saturating_add(n_usize as u64);
                if total > max_bytes {
                    return Ok(Err(total));
                }
                let region_res = env.get_byte_array_region(&jbuf, 0, &mut host_buf[..n_usize]);
                if clear_exc(env) {
                    return Err("JNI get_byte_array_region threw exception".into());
                }
                region_res.map_err(|e| e.to_string())?;
                let bytes =
                    unsafe { std::slice::from_raw_parts(host_buf.as_ptr() as *const u8, n_usize) };
                if head.len() < 64 {
                    let take = (64 - head.len()).min(bytes.len());
                    head.extend_from_slice(&bytes[..take]);
                }
                dst.write_all(bytes).map_err(|e| e.to_string())?;
            }
            dst.flush().map_err(|e| e.to_string())?;
            Ok(Ok(total))
        })();

        // Unconditionally clear any pending Java exception BEFORE calling `close()` so ART
        // CheckJNI never aborts when `read()` threw an IOException/SecurityException.
        let _ = clear_exc(env);
        let _ = env.call_method(&stream_obj, "close", "()V", &[]);
        let _ = clear_exc(env);

        match copy_res {
            Ok(Ok(sz)) => Ok(Ok((dst_path, sz, head))),
            Ok(Err(oversized)) => {
                drop(dst);
                let _ = std::fs::remove_file(&dst_path);
                Ok(Err(oversized))
            }
            Err(e) => {
                drop(dst);
                let _ = std::fs::remove_file(&dst_path);
                Err(e)
            }
        }
    }

    fn probe_android_media_meta(
        env: &mut JNIEnv<'_>,
        path: &Path,
        is_video: bool,
    ) -> (Option<u32>, Option<u32>, Option<f64>) {
        let Some(path_str) = path.to_str() else {
            return (None, None, None);
        };
        if is_video {
            let Ok(retriever) = env.new_object("android/media/MediaMetadataRetriever", "()V", &[])
            else {
                let _ = clear_exc(env);
                return (None, None, None);
            };
            if clear_exc(env) {
                return (None, None, None);
            }
            let Ok(jpath) = env.new_string(path_str) else {
                let _ = clear_exc(env);
                let _ = env.call_method(&retriever, "release", "()V", &[]);
                let _ = clear_exc(env);
                return (None, None, None);
            };
            let mut out = (None, None, None);
            let set_res = env.call_method(
                &retriever,
                "setDataSource",
                "(Ljava/lang/String;)V",
                &[JValue::Object(&jpath)],
            );
            // Always clear exception unconditionally before `extractMetadata` or `release()`.
            let set_exc = clear_exc(env);
            if !set_exc && set_res.is_ok() {
                let get_meta = |env: &mut JNIEnv<'_>, key: i32| -> Option<String> {
                    let res = env.call_method(
                        &retriever,
                        "extractMetadata",
                        "(I)Ljava/lang/String;",
                        &[JValue::Int(key)],
                    );
                    if clear_exc(env) {
                        return None;
                    }
                    let v = res.ok()?.l().ok()?;
                    if v.is_null() {
                        return None;
                    }
                    let s = env.get_string(&JString::from(v)).ok().map(String::from);
                    let _ = clear_exc(env);
                    s
                };
                // METADATA_KEY_DURATION=9, VIDEO_WIDTH=18, VIDEO_HEIGHT=19, VIDEO_ROTATION=24
                let dur = get_meta(env, 9)
                    .and_then(|s| s.parse::<f64>().ok())
                    .map(|ms| ms / 1000.0)
                    .filter(|&s| s > 0.05);
                let w = get_meta(env, 18)
                    .and_then(|s| s.parse::<u32>().ok())
                    .filter(|&v| v > 0);
                let h = get_meta(env, 19)
                    .and_then(|s| s.parse::<u32>().ok())
                    .filter(|&v| v > 0);
                let rot = get_meta(env, 24)
                    .and_then(|s| s.parse::<i32>().ok())
                    .unwrap_or(0)
                    .rem_euclid(360);
                out = if rot == 90 || rot == 270 {
                    (h, w, dur)
                } else {
                    (w, h, dur)
                };
            }
            let _ = clear_exc(env);
            let _ = env.call_method(&retriever, "release", "()V", &[]);
            let _ = clear_exc(env);
            return out;
        }

        // Image bounds via BitmapFactory.Options { inJustDecodeBounds = true }
        let Ok(opts) = env.new_object("android/graphics/BitmapFactory$Options", "()V", &[]) else {
            let _ = clear_exc(env);
            return (None, None, None);
        };
        let _ = env.set_field(&opts, "inJustDecodeBounds", "Z", JValue::Bool(1));
        let _ = clear_exc(env);
        if let Ok(jpath) = env.new_string(path_str) {
            let _ = env.call_static_method(
                "android/graphics/BitmapFactory",
                "decodeFile",
                "(Ljava/lang/String;Landroid/graphics/BitmapFactory$Options;)Landroid/graphics/Bitmap;",
                &[JValue::Object(&jpath), JValue::Object(&opts)],
            );
            if !clear_exc(env) {
                let w = env
                    .get_field(&opts, "outWidth", "I")
                    .and_then(|v| v.i())
                    .ok()
                    .filter(|&v| v > 0)
                    .map(|v| v as u32);
                let _ = clear_exc(env);
                let h = env
                    .get_field(&opts, "outHeight", "I")
                    .and_then(|v| v.i())
                    .ok()
                    .filter(|&v| v > 0)
                    .map(|v| v as u32);
                let _ = clear_exc(env);
                // Transpose display dimensions when EXIF orientation rotates 90°/270° (values 5..=8).
                let mut orient = 1i32;
                let exif_res = env.new_object(
                    "android/media/ExifInterface",
                    "(Ljava/lang/String;)V",
                    &[JValue::Object(&jpath)],
                );
                let exif_exc = clear_exc(env);
                if !exif_exc
                    && let Ok(exif) = exif_res
                    && let Ok(tag) = env.new_string("Orientation")
                {
                    let o_res = env.call_method(
                        &exif,
                        "getAttributeInt",
                        "(Ljava/lang/String;I)I",
                        &[JValue::Object(&tag), JValue::Int(1)],
                    );
                    if !clear_exc(env)
                        && let Ok(o) = o_res.and_then(|v| v.i())
                    {
                        orient = o;
                    }
                    let _ = clear_exc(env);
                }
                return if matches!(orient, 5..=8) {
                    (h, w, None)
                } else {
                    (w, h, None)
                };
            }
        }
        let _ = clear_exc(env);
        (None, None, None)
    }

    fn recycle_bitmap(env: &mut JNIEnv<'_>, bmp: &JObject<'_>) {
        if !bmp.is_null() {
            let _ = clear_exc(env);
            let _ = env.call_method(bmp, "recycle", "()V", &[]);
            let _ = clear_exc(env);
        }
    }

    fn transform_bitmap_jni(
        path: &Path,
        name: &str,
        max_dim: Option<u32>,
        encode_jpeg: bool,
        quality_pct: i32,
        rotation_quarter_turns: u8,
    ) -> Option<(String, String, Vec<u8>)> {
        const MAX_ORIGINAL_BITMAP_DIM: i32 = 16_384;
        const MAX_ORIGINAL_BITMAP_PIXELS: u64 = 64_000_000;

        let path_str = path.to_str()?;
        let turns = rotation_quarter_turns % 4;
        with_android_ctx(|env, _| {
            let jpath_res = env.new_string(path_str);
            let jpath_exc = clear_exc(env);
            let jpath = match jpath_res {
                Ok(s) if !jpath_exc && !s.is_null() => s,
                Ok(_) => return Err("new_string returned null".into()),
                Err(e) => return Err(format!("new_string failed: {e}")),
            };
            // Read EXIF orientation so we bake EXIF + user rotation in one Matrix pass.
            let mut exif_orient: i32 = 1;
            if let Ok(exif) = env.new_object(
                "android/media/ExifInterface",
                "(Ljava/lang/String;)V",
                &[JValue::Object(&jpath)],
            ) && !clear_exc(env)
                && !exif.is_null()
                && let Ok(tag) = env.new_string("Orientation")
                && !clear_exc(env)
                && let Ok(o) = env
                    .call_method(
                        &exif,
                        "getAttributeInt",
                        "(Ljava/lang/String;I)I",
                        &[JValue::Object(&tag), JValue::Int(1)],
                    )
                    .and_then(|v| v.i())
                && !clear_exc(env)
            {
                exif_orient = o;
            }
            let _ = clear_exc(env);

            // Probe bounds first so huge camera photos use hardware `inSampleSize`.
            let opts_res = env.new_object("android/graphics/BitmapFactory$Options", "()V", &[]);
            let opts_exc = clear_exc(env);
            let opts = match opts_res {
                Ok(o) if !opts_exc && !o.is_null() => o,
                Ok(_) => return Err("BitmapFactory$Options returned null".into()),
                Err(e) => return Err(format!("BitmapFactory$Options failed: {e}")),
            };
            let _ = env.set_field(&opts, "inJustDecodeBounds", "Z", JValue::Bool(1));
            let _ = clear_exc(env);
            let _ = env.call_static_method(
                "android/graphics/BitmapFactory",
                "decodeFile",
                "(Ljava/lang/String;Landroid/graphics/BitmapFactory$Options;)Landroid/graphics/Bitmap;",
                &[JValue::Object(&jpath), JValue::Object(&opts)],
            );
            let _ = clear_exc(env);
            let raw_w = env
                .get_field(&opts, "outWidth", "I")
                .and_then(|v| v.i())
                .unwrap_or(0);
            let _ = clear_exc(env);
            let raw_h = env
                .get_field(&opts, "outHeight", "I")
                .and_then(|v| v.i())
                .unwrap_or(0);
            let _ = clear_exc(env);
            if raw_w <= 0 || raw_h <= 0 {
                return Err("unreadable bitmap bounds".into());
            }

            let raw_pixels = (raw_w as u64).saturating_mul(raw_h as u64);
            if max_dim.is_none()
                && (raw_w > MAX_ORIGINAL_BITMAP_DIM
                    || raw_h > MAX_ORIGINAL_BITMAP_DIM
                    || raw_pixels > MAX_ORIGINAL_BITMAP_PIXELS)
            {
                return Err("bitmap dimensions exceed original rotation safety cap".into());
            }

            let mut sample_size: i32 = 1;
            if let Some(limit) = max_dim {
                let lim = limit.clamp(640, 4096) as i32;
                let longer = raw_w.max(raw_h);
                while let Some(next_sample) = sample_size.checked_mul(2) {
                    if longer / next_sample >= lim {
                        sample_size = next_sample;
                    } else {
                        break;
                    }
                }
            }
            let _ = env.set_field(&opts, "inJustDecodeBounds", "Z", JValue::Bool(0));
            let _ = clear_exc(env);
            let _ = env.set_field(&opts, "inSampleSize", "I", JValue::Int(sample_size));
            let _ = clear_exc(env);

            let bmp_res = env
                .call_static_method(
                    "android/graphics/BitmapFactory",
                    "decodeFile",
                    "(Ljava/lang/String;Landroid/graphics/BitmapFactory$Options;)Landroid/graphics/Bitmap;",
                    &[JValue::Object(&jpath), JValue::Object(&opts)],
                )
                .and_then(|v| v.l());
            let decode_exc = clear_exc(env);
            let bmp = match bmp_res {
                Ok(obj) if !decode_exc && !obj.is_null() => obj,
                Ok(obj) => {
                    recycle_bitmap(env, &obj);
                    return Err("BitmapFactory.decodeFile returned null".into());
                }
                Err(e) => return Err(format!("decodeFile failed: {e}")),
            };

            let bw_res = env
                .call_method(&bmp, "getWidth", "()I", &[])
                .and_then(|v| v.i());
            let bw_exc = clear_exc(env);
            let bh_res = env
                .call_method(&bmp, "getHeight", "()I", &[])
                .and_then(|v| v.i());
            let bh_exc = clear_exc(env);
            let (bw, bh) = match (bw_res, bh_res) {
                (Ok(w), Ok(h)) if !bw_exc && !bh_exc && w > 0 && h > 0 => (w, h),
                _ => {
                    recycle_bitmap(env, &bmp);
                    return Err("zero bitmap dimensions".into());
                }
            };
            let decoded_pixels = (bw as u64).saturating_mul(bh as u64);
            if max_dim.is_none()
                && (bw > MAX_ORIGINAL_BITMAP_DIM
                    || bh > MAX_ORIGINAL_BITMAP_DIM
                    || decoded_pixels > MAX_ORIGINAL_BITMAP_PIXELS)
            {
                recycle_bitmap(env, &bmp);
                return Err("decoded bitmap dimensions exceed safety cap".into());
            }

            let matrix_res = env.new_object("android/graphics/Matrix", "()V", &[]);
            let matrix_exc = clear_exc(env);
            let matrix = match matrix_res {
                Ok(m) if !matrix_exc && !m.is_null() => m,
                Ok(_) => {
                    recycle_bitmap(env, &bmp);
                    return Err("Matrix returned null".into());
                }
                Err(e) => {
                    recycle_bitmap(env, &bmp);
                    return Err(format!("Matrix failed: {e}"));
                }
            };
            let (exif_deg, flip_x) =
                super::media_helpers::exif_orientation_to_deg_and_flip(exif_orient);
            if flip_x {
                let res = env.call_method(
                    &matrix,
                    "postScale",
                    "(FF)Z",
                    &[JValue::Float(-1.0), JValue::Float(1.0)],
                );
                if clear_exc(env) || res.is_err() {
                    recycle_bitmap(env, &bmp);
                    return Err("Matrix.postScale(flip) failed".into());
                }
            }
            let total_deg = (exif_deg + f32::from(turns) * 90.0) % 360.0;
            if total_deg.abs() > 0.1 {
                let res = env.call_method(
                    &matrix,
                    "postRotate",
                    "(F)Z",
                    &[JValue::Float(total_deg)],
                );
                if clear_exc(env) || res.is_err() {
                    recycle_bitmap(env, &bmp);
                    return Err("Matrix.postRotate failed".into());
                }
            }
            if let Some(limit) = max_dim {
                let lim = limit.clamp(640, 4096) as f32;
                let longer = bw.max(bh) as f32;
                if longer > lim {
                    let s = lim / longer;
                    let res = env.call_method(
                        &matrix,
                        "postScale",
                        "(FF)Z",
                        &[JValue::Float(s), JValue::Float(s)],
                    );
                    if clear_exc(env) || res.is_err() {
                        recycle_bitmap(env, &bmp);
                        return Err("Matrix.postScale(resize) failed".into());
                    }
                }
            }

            let transformed_res = env
                .call_static_method(
                    "android/graphics/Bitmap",
                    "createBitmap",
                    "(Landroid/graphics/Bitmap;IIIILandroid/graphics/Matrix;Z)Landroid/graphics/Bitmap;",
                    &[
                        JValue::Object(&bmp),
                        JValue::Int(0),
                        JValue::Int(0),
                        JValue::Int(bw),
                        JValue::Int(bh),
                        JValue::Object(&matrix),
                        JValue::Bool(1),
                    ],
                )
                .and_then(|v| v.l());
            let create_exc = clear_exc(env);
            let transformed = match transformed_res {
                Ok(obj) if !create_exc && !obj.is_null() => obj,
                Ok(obj) => {
                    let same = !obj.is_null() && env.is_same_object(&bmp, &obj).unwrap_or(false);
                    let _ = clear_exc(env);
                    if !same {
                        recycle_bitmap(env, &obj);
                    }
                    recycle_bitmap(env, &bmp);
                    return Err("createBitmap returned null".into());
                }
                Err(e) => {
                    recycle_bitmap(env, &bmp);
                    return Err(format!("createBitmap failed: {e}"));
                }
            };
            let same_obj = env.is_same_object(&bmp, &transformed).unwrap_or(false);
            let _ = clear_exc(env);
            if !same_obj {
                recycle_bitmap(env, &bmp);
            }

            let baos_res = env.new_object("java/io/ByteArrayOutputStream", "()V", &[]);
            let baos_exc = clear_exc(env);
            let baos = match baos_res {
                Ok(obj) if !baos_exc && !obj.is_null() => obj,
                Ok(_) => {
                    recycle_bitmap(env, &transformed);
                    return Err("ByteArrayOutputStream returned null".into());
                }
                Err(e) => {
                    recycle_bitmap(env, &transformed);
                    return Err(format!("ByteArrayOutputStream failed: {e}"));
                }
            };
            let fmt_field = if encode_jpeg { "JPEG" } else { "PNG" };
            let fmt_res = env
                .get_static_field(
                    "android/graphics/Bitmap$CompressFormat",
                    fmt_field,
                    "Landroid/graphics/Bitmap$CompressFormat;",
                )
                .and_then(|v| v.l());
            let fmt_exc = clear_exc(env);
            let fmt_obj = match fmt_res {
                Ok(obj) if !fmt_exc && !obj.is_null() => obj,
                Ok(_) => {
                    recycle_bitmap(env, &transformed);
                    return Err(format!("CompressFormat.{fmt_field} returned null"));
                }
                Err(e) => {
                    recycle_bitmap(env, &transformed);
                    return Err(format!("CompressFormat.{fmt_field} failed: {e}"));
                }
            };
            let ok = env
                .call_method(
                    &transformed,
                    "compress",
                    "(Landroid/graphics/Bitmap$CompressFormat;ILjava/io/OutputStream;)Z",
                    &[
                        JValue::Object(&fmt_obj),
                        JValue::Int(quality_pct.clamp(45, 100)),
                        JValue::Object(&baos),
                    ],
                )
                .and_then(|v| v.z())
                .unwrap_or(false);
            let compress_exc = clear_exc(env);
            recycle_bitmap(env, &transformed);
            if compress_exc || !ok {
                return Err("Bitmap.compress failed".into());
            }
            let jbytes_res = env
                .call_method(&baos, "toByteArray", "()[B", &[])
                .and_then(|v| v.l());
            let to_bytes_exc = clear_exc(env);
            let jbytes = match jbytes_res {
                Ok(obj) if !to_bytes_exc && !obj.is_null() => obj,
                Ok(_) => return Err("toByteArray returned null".into()),
                Err(e) => return Err(format!("toByteArray failed: {e}")),
            };
            let arr = JByteArray::from(jbytes);
            let out_bytes_res = env.convert_byte_array(&arr);
            let conv_exc = clear_exc(env);
            let out_bytes = match out_bytes_res {
                Ok(bytes) if !conv_exc => bytes,
                Ok(_) => return Err("convert_byte_array threw exception".into()),
                Err(e) => return Err(format!("convert_byte_array failed: {e}")),
            };
            if out_bytes.is_empty() {
                return Err("empty compressed bitmap".into());
            }
            if encode_jpeg {
                Ok((
                    replace_extension(name, "jpg"),
                    "image/jpeg".to_string(),
                    out_bytes,
                ))
            } else {
                Ok((
                    replace_extension(name, "png"),
                    "image/png".to_string(),
                    out_bytes,
                ))
            }
        })
        .ok()
    }

    pub(super) fn compress_image_jpeg(
        path: &Path,
        name: &str,
        max_dim: u32,
        jpeg_quality: f32,
        rotation_quarter_turns: u8,
    ) -> Option<(String, String, Vec<u8>)> {
        let turns = rotation_quarter_turns % 4;
        if turns != 0 {
            let q_pct = (jpeg_quality.clamp(0.45, 0.95) * 100.0).round() as i32;
            return transform_bitmap_jni(path, name, Some(max_dim), true, q_pct, turns);
        }
        let orig_len = std::fs::metadata(path).ok()?.len();
        let mut req = nsh_core::picker::PickRequest::new(false, 1);
        req.max_dimension = Some(nsh_core::geometry::DevicePixels(
            max_dim.clamp(640, 4096) as i32
        ));
        req.quality = Some(nsh_core::geometry::Percentage(
            jpeg_quality.clamp(0.45, 0.95),
        ));
        req.format = nsh_core::picker::PickFormat::Compatible;
        let prepared = nsh::picker::prepare_image(path, name, &req)?;
        let out_bytes = prepared.data.bytes().to_vec();
        let needs_compat = name.to_ascii_lowercase().ends_with(".heic")
            || name.to_ascii_lowercase().ends_with(".heif");
        if out_bytes.is_empty() || (!needs_compat && (out_bytes.len() as u64) >= orig_len) {
            return None;
        }
        let out_name = if prepared.mime == "image/jpeg" {
            replace_extension(name, "jpg")
        } else {
            prepared.name
        };
        Some((out_name, prepared.mime, out_bytes))
    }

    pub(super) fn rotate_image_original(
        path: &Path,
        name: &str,
        mime: &str,
        rotation_quarter_turns: u8,
    ) -> Option<(String, String, Vec<u8>)> {
        let m = mime.trim().to_ascii_lowercase();
        let low = name.to_ascii_lowercase();
        let prefer_jpeg = matches!(
            m.as_str(),
            "image/jpeg" | "image/jpg" | "image/heic" | "image/heif"
        ) || low.ends_with(".jpg")
            || low.ends_with(".jpeg")
            || low.ends_with(".heic")
            || low.ends_with(".heif");
        transform_bitmap_jni(path, name, None, prefer_jpeg, 95, rotation_quarter_turns)
    }

    pub(super) fn pick_photos_and_videos(
        options: NativeMediaPickerOptions,
        on_progress: ProgressCallback,
    ) -> Option<Vec<NativePickedMedia>> {
        sweep_staging_dir();
        // Start `ACTION_PICK_IMAGES` directly on API 33+ / R-Ext2 (avoiding Android 11+
        // package-visibility false negatives from `resolveActivity`), falling back cleanly
        // to `ACTION_GET_CONTENT` (`image/*` + `video/*`) if `ActivityError::NotFound`.
        let res = with_android_ctx(|env, _ctx| {
            if supports_system_photo_picker(env) {
                let intent =
                    build_system_photo_picker_intent(env, options.limit, options.images_only)?;
                let fut = activity::start_for_result(env, &intent);
                match block_on(fut) {
                    Ok(ans) => return Ok(ans),
                    Err(activity::ActivityError::NotFound) => {}
                    Err(e) => return Err(e.to_string()),
                }
            }
            let fallback =
                build_get_content_media_intent(env, options.limit, options.images_only)?;
            let fut = activity::start_for_result(env, &fallback);
            block_on(fut).map_err(|e| e.to_string())
        })
        .ok()?;
        if res.code != activity::RESULT_OK {
            return Some(Vec::new());
        }
        let Some(data_ref) = res.data else {
            return Some(Vec::new());
        };

        let uris = with_android_ctx(|env, _ctx| {
            Ok(extract_result_uris(
                env,
                data_ref.as_obj(),
                options.limit as usize,
            ))
        })
        .unwrap_or_default();

        if uris.is_empty() {
            return Some(Vec::new());
        }

        let total = uris.len();
        on_progress(NativeMediaProgress {
            completed: 0,
            total,
            current_name: String::new(),
            fraction: 0.04,
        });

        let budget = BatchMemoryBudget::new(MAX_BATCH_MEMORY_BYTES);
        let mut results = Vec::with_capacity(total);

        for (idx, uri_ref) in uris.into_iter().enumerate() {
            let item = with_android_ctx(|env, app_ctx| {
                let resolver = env
                    .call_method(
                        app_ctx,
                        "getContentResolver",
                        "()Landroid/content/ContentResolver;",
                        &[],
                    )
                    .map_err(|e| e.to_string())?
                    .l()
                    .map_err(|e| e.to_string())?;
                if resolver.is_null() || clear_exc(env) {
                    return Err("getContentResolver returned null".into());
                }

                let (raw_name, raw_mime, opt_size) =
                    query_uri_meta(env, &resolver, uri_ref.as_obj());
                let preliminary_video = is_video_mime_or_name(&raw_mime, &raw_name);
                if options.images_only && preliminary_video {
                    return Err("skipped video when images_only is set".into());
                }
                let display_name = compose_filename(&raw_name, "", preliminary_video);

                on_progress(NativeMediaProgress {
                    completed: idx,
                    total,
                    current_name: display_name.clone(),
                    fraction: (idx as f32 / total as f32).clamp(0.05, 0.95),
                });

                if let Some(sz) = opt_size
                    && sz > options.max_bytes
                {
                    return Ok(NativePickedMedia::TooLarge {
                        name: display_name,
                        size: sz,
                    });
                }

                let ext_hint = Path::new(&display_name)
                    .extension()
                    .and_then(|s| s.to_str())
                    .unwrap_or(if preliminary_video { "mp4" } else { "jpg" });
                match stream_uri_to_staging(
                    env,
                    &resolver,
                    uri_ref.as_obj(),
                    ext_hint,
                    options.max_bytes,
                )? {
                    Ok((staged_path, size_bytes, head)) => {
                        let verified =
                            crate::share::detect_verified_gallery_media_from_bytes(&head);
                        let is_video = verified.map(|v| v.is_video).unwrap_or(preliminary_video);
                        let mime = if let Some(v) = verified {
                            v.mime.to_string()
                        } else if !raw_mime.is_empty() && raw_mime != "application/octet-stream" {
                            raw_mime
                        } else {
                            default_mime_for(&display_name, is_video)
                        };
                        let fallback_hint = match mime.as_str() {
                            "video/mp4" => "video.mp4",
                            "video/quicktime" => "video.mov",
                            "video/webm" => "video.webm",
                            "video/3gpp" => "video.3gp",
                            "image/png" => "photo.png",
                            "image/gif" => "photo.gif",
                            "image/webp" => "photo.webp",
                            "image/heic" => "photo.heic",
                            "image/heif" => "photo.heif",
                            _ if is_video => "video.mp4",
                            _ => "photo.jpg",
                        };
                        let final_name = compose_filename(&raw_name, fallback_hint, is_video);

                        if options.stage_to_disk {
                            let (width, height, duration_secs) =
                                probe_android_media_meta(env, &staged_path, is_video);
                            Ok(NativePickedMedia::StagedFile {
                                path: staged_path,
                                name: final_name,
                                mime,
                                size_bytes,
                                is_video,
                                width,
                                height,
                                duration_secs,
                            })
                        } else {
                            let picked = read_picked_file_bounded(
                                &staged_path,
                                final_name.clone(),
                                mime,
                                options.max_bytes,
                                &budget,
                            )
                            .unwrap_or_else(|e| {
                                NativePickedMedia::Failed {
                                    name: final_name,
                                    reason: e.to_string(),
                                }
                            });
                            let _ = std::fs::remove_file(&staged_path);
                            Ok(picked)
                        }
                    }
                    Err(oversized) => Ok(NativePickedMedia::TooLarge {
                        name: display_name,
                        size: oversized,
                    }),
                }
            })
            .unwrap_or_else(|reason| NativePickedMedia::Failed {
                name: format!("media-{}.bin", idx + 1),
                reason,
            });

            results.push(item);
            on_progress(NativeMediaProgress {
                completed: idx + 1,
                total,
                current_name: String::new(),
                fraction: ((idx + 1) as f32 / total as f32).clamp(0.0, 1.0),
            });
        }

        Some(results)
    }

    pub(super) fn capture_camera(mode: NativeCameraMode, max_bytes: u64) -> NativeCameraOutcome {
        sweep_staging_dir();
        let is_video = mode == NativeCameraMode::Video;
        let out_suffix = if is_video {
            "capture.mp4"
        } else {
            "capture.jpg"
        };

        let setup = with_android_ctx(|env, _ctx| {
            let out_file = activity::output_file(env, out_suffix).map_err(|e| e.to_string())?;
            let action_str = if is_video {
                "android.media.action.VIDEO_CAPTURE"
            } else {
                "android.media.action.IMAGE_CAPTURE"
            };
            let action = env.new_string(action_str).map_err(|e| e.to_string())?;
            let intent = env
                .new_object(
                    "android/content/Intent",
                    "(Ljava/lang/String;)V",
                    &[JValue::Object(&action)],
                )
                .map_err(|e| e.to_string())?;

            let k_out = env.new_string("output").map_err(|e| e.to_string())?;
            let put_out = env.call_method(
                &intent,
                "putExtra",
                "(Ljava/lang/String;Landroid/os/Parcelable;)Landroid/content/Intent;",
                &[
                    JValue::Object(&k_out),
                    JValue::Object(out_file.uri.as_obj()),
                ],
            );
            if clear_exc(env) || put_out.is_err() {
                let _ = std::fs::remove_file(&out_file.path);
                return Err("failed to attach camera output URI".into());
            }
            // FLAG_GRANT_READ_URI_PERMISSION (1) | FLAG_GRANT_WRITE_URI_PERMISSION (2)
            let add_flags = env.call_method(
                &intent,
                "addFlags",
                "(I)Landroid/content/Intent;",
                &[JValue::Int(3)],
            );
            if clear_exc(env) || add_flags.is_err() {
                let _ = std::fs::remove_file(&out_file.path);
                return Err("failed to grant camera URI permissions".into());
            }
            // Also attach ClipData URI so OEM cameras reliably receive URI write grants.
            if let Ok(empty) = env.new_string("") {
                let clip_res = env.call_static_method(
                    "android/content/ClipData",
                    "newRawUri",
                    "(Ljava/lang/CharSequence;Landroid/net/Uri;)Landroid/content/ClipData;",
                    &[
                        JValue::Object(&empty),
                        JValue::Object(out_file.uri.as_obj()),
                    ],
                );
                if !clear_exc(env)
                    && let Ok(clip_v) = clip_res
                    && let Ok(clip) = clip_v.l()
                    && !clip.is_null()
                {
                    let _ = env.call_method(
                        &intent,
                        "setClipData",
                        "(Landroid/content/ClipData;)V",
                        &[JValue::Object(&clip)],
                    );
                    let _ = clear_exc(env);
                }
            }
            let _ = clear_exc(env);
            if is_video {
                if let Ok(k_q) = env.new_string("android.intent.extra.videoQuality") {
                    let _ = env.call_method(
                        &intent,
                        "putExtra",
                        "(Ljava/lang/String;I)Landroid/content/Intent;",
                        &[JValue::Object(&k_q), JValue::Int(1)],
                    );
                }
                let _ = clear_exc(env);
                if let Ok(k_dur) = env.new_string("android.intent.extra.durationLimit") {
                    let _ = env.call_method(
                        &intent,
                        "putExtra",
                        "(Ljava/lang/String;I)Landroid/content/Intent;",
                        &[JValue::Object(&k_dur), JValue::Int(300)],
                    );
                }
                let _ = clear_exc(env);
                if let Ok(k_sz) = env.new_string("android.intent.extra.sizeLimit") {
                    let clamped_limit = max_bytes.min(i64::MAX as u64) as i64;
                    let _ = env.call_method(
                        &intent,
                        "putExtra",
                        "(Ljava/lang/String;J)Landroid/content/Intent;",
                        &[JValue::Object(&k_sz), JValue::Long(clamped_limit)],
                    );
                }
                let _ = clear_exc(env);
            }

            // Start camera activity directly instead of pre-gating on `resolveActivity`
            // (Android 11+ package visibility can return null even when a camera exists);
            // `ActivityError::NotFound` cleanly maps to `NO_CAMERA_APP`.
            let fut = activity::start_for_result(env, &intent);
            let res = block_on(fut).map_err(|e| {
                let _ = std::fs::remove_file(&out_file.path);
                match e {
                    activity::ActivityError::NotFound => "NO_CAMERA_APP".to_string(),
                    other => other.to_string(),
                }
            })?;
            Ok((out_file.path, res))
        });

        let (raw_path, res) = match setup {
            Ok(pair) => pair,
            Err(e) if e == "NO_CAMERA_APP" => {
                return NativeCameraOutcome::Unavailable(
                    "no installed camera app handles this capture intent".into(),
                );
            }
            Err(e) => return NativeCameraOutcome::Unavailable(e),
        };

        if res.code != activity::RESULT_OK {
            let _ = std::fs::remove_file(&raw_path);
            return NativeCameraOutcome::Cancelled;
        }

        let name = format!(
            "{}_{}.{}",
            if is_video { "video" } else { "photo" },
            &uuid::Uuid::new_v4().simple().to_string()[..8],
            if is_video { "mp4" } else { "jpg" }
        );
        let ext = if is_video { "mp4" } else { "jpg" };

        let written_len = std::fs::metadata(&raw_path).map(|m| m.len()).unwrap_or(0);
        let staged_res = if written_len > 0 {
            let moved =
                super::media_helpers::copy_file_to_staging_bounded(&raw_path, ext, max_bytes)
                    .map_err(|e| e.to_string());
            let _ = std::fs::remove_file(&raw_path);
            moved
        } else {
            let _ = std::fs::remove_file(&raw_path);
            // Some OEM video cameras ignore EXTRA_OUTPUT and return a content:// URI in `data`.
            match res.data {
                Some(data_ref) => with_android_ctx(|env, app_ctx| {
                    let uris = extract_result_uris(env, data_ref.as_obj(), 1);
                    let Some(uri_ref) = uris.into_iter().next() else {
                        return Err("camera returned empty output".into());
                    };
                    let resolver_res = env.call_method(
                        app_ctx,
                        "getContentResolver",
                        "()Landroid/content/ContentResolver;",
                        &[],
                    );
                    if clear_exc(env) {
                        return Err("getContentResolver threw exception".into());
                    }
                    let resolver = resolver_res
                        .map_err(|e| e.to_string())?
                        .l()
                        .map_err(|e| e.to_string())?;
                    if resolver.is_null() {
                        return Err("ContentResolver was null".into());
                    }
                    match stream_uri_to_staging(env, &resolver, uri_ref.as_obj(), ext, max_bytes)? {
                        Ok((p, sz, _)) => Ok(Ok((p, sz))),
                        Err(sz) => Ok(Err(sz)),
                    }
                }),
                None => Err("camera returned empty output".into()),
            }
        };

        match staged_res {
            Ok(Ok((staged_path, size_bytes))) => {
                let (width, height, duration_secs) = with_android_ctx(|env, _| {
                    Ok(probe_android_media_meta(env, &staged_path, is_video))
                })
                .unwrap_or((None, None, None));
                NativeCameraOutcome::Captured(NativePickedMedia::StagedFile {
                    path: staged_path,
                    name,
                    mime: if is_video {
                        "video/mp4".into()
                    } else {
                        "image/jpeg".into()
                    },
                    size_bytes,
                    is_video,
                    width,
                    height,
                    duration_secs,
                })
            }
            Ok(Err(size)) => {
                NativeCameraOutcome::Captured(NativePickedMedia::TooLarge { name, size })
            }
            Err(reason) => {
                NativeCameraOutcome::Captured(NativePickedMedia::Failed { name, reason })
            }
        }
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::media_helpers::{
        BatchMemoryBudget, MAX_BATCH_MEMORY_BYTES, compose_filename, copy_file_to_staging_bounded,
        default_mime_for, is_video_mime_or_name, read_picked_file_bounded,
        remove_if_inside_staging, replace_extension,
    };
    use super::{NativeMediaPickerOptions, NativePickedMedia};

    #[test]
    fn exif_orientation_matrix_params_match_all_8_exif_cases() {
        // Apply `flip_x` (if true) then clockwise rotation in screen coords (+X right, +Y down)
        // to canonical unit vectors `(1, 0)` (right) and `(0, 1)` (down) and verify against
        // standard EXIF orientation definitions.
        let apply = |orient: i32, (x, y): (i32, i32)| -> (i32, i32) {
            let (deg, flip_x) = super::media_helpers::exif_orientation_to_deg_and_flip(orient);
            let (u, v) = if flip_x { (-x, y) } else { (x, y) };
            match deg.round() as i32 {
                90 => (-v, u),
                180 => (-u, -v),
                270 => (v, -u),
                _ => (u, v),
            }
        };
        // 1: identity
        assert_eq!(apply(1, (1, 0)), (1, 0));
        assert_eq!(apply(1, (0, 1)), (0, 1));
        // 2: horizontal mirror
        assert_eq!(apply(2, (1, 0)), (-1, 0));
        assert_eq!(apply(2, (0, 1)), (0, 1));
        // 3: 180°
        assert_eq!(apply(3, (1, 0)), (-1, 0));
        assert_eq!(apply(3, (0, 1)), (0, -1));
        // 4: vertical mirror
        assert_eq!(apply(4, (1, 0)), (1, 0));
        assert_eq!(apply(4, (0, 1)), (0, -1));
        // 5: transpose (swap x & y)
        assert_eq!(apply(5, (1, 0)), (0, 1));
        assert_eq!(apply(5, (0, 1)), (1, 0));
        // 6: 90° CW
        assert_eq!(apply(6, (1, 0)), (0, 1));
        assert_eq!(apply(6, (0, 1)), (-1, 0));
        // 7: transverse (swap & negate x & y)
        assert_eq!(apply(7, (1, 0)), (0, -1));
        assert_eq!(apply(7, (0, 1)), (-1, 0));
        // 8: 270° CW (90° CCW)
        assert_eq!(apply(8, (1, 0)), (0, -1));
        assert_eq!(apply(8, (0, 1)), (1, 0));
    }

    #[test]
    fn compose_filename_sanitizes_path_traversal_separators_and_control_chars() {
        assert_eq!(
            compose_filename("../../etc/passwd", "/tmp/img_1.jpg", false),
            "passwd.jpg"
        );
        assert_eq!(
            compose_filename("foo/bar\\baz.png", "/tmp/x.jpg", false),
            "baz.png"
        );
        assert_eq!(
            compose_filename("bad\0name\r\n\t.heic", "/tmp/x.jpg", false),
            "badname.heic"
        );
        assert_eq!(
            compose_filename("..", "/tmp/IMG_001.png", false),
            "IMG_001.png"
        );
        assert_eq!(
            compose_filename("foo/..", "/tmp/clip.mp4", true),
            "clip.mp4"
        );
        assert_eq!(compose_filename("...", "", false), "photo.jpg");
        assert_eq!(compose_filename("///", "", true), "video.mov");
        assert_eq!(
            compose_filename("my..vacation..shot", "/tmp/a.jpeg", false),
            "my_vacation_shot.jpeg"
        );
        assert_eq!(replace_extension("IMG_001.HEIC", "jpg"), "IMG_001.jpg");
        assert_eq!(replace_extension("clip.mov", "mp4"), "clip.mp4");
        assert_eq!(default_mime_for("clip.mp4", true), "video/mp4");
        assert_eq!(default_mime_for("photo.heic", false), "image/heic");
        assert!(is_video_mime_or_name("video/mp4", "x"));
        assert!(is_video_mime_or_name("", "demo.MOV"));
        assert!(!is_video_mime_or_name("image/jpeg", "photo.jpg"));
        const { assert!(MAX_BATCH_MEMORY_BYTES >= 64 * 1024 * 1024) };
        for candidate in [
            compose_filename("../../etc/passwd", "/tmp/a.jpg", false),
            compose_filename("a\\b\\..\\c\0d.png", "/tmp/a.png", false),
            compose_filename("../..", "../../evil", false),
            compose_filename("photo\u{202E}gnp.exe", "/tmp/a.png", false),
            compose_filename("clip\u{2066}fake\u{2069}.mp4", "/tmp/a.mp4", true),
        ] {
            assert!(!candidate.contains('/'));
            assert!(!candidate.contains('\\'));
            assert!(!candidate.contains(".."));
            assert!(!candidate.chars().any(char::is_control));
            assert!(!candidate.chars().any(|c| matches!(
                c,
                '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}'
            )));
        }
    }

    #[test]
    fn bounded_read_enforces_per_file_and_cumulative_batch_caps() {
        let dir = std::env::temp_dir().join(format!("oarchat-media-cap-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).expect("create temp dir");
        let f1 = dir.join("one.bin");
        let f2 = dir.join("two.bin");
        let f3 = dir.join("three.bin");
        std::fs::write(&f1, vec![1u8; 60]).expect("write f1");
        std::fs::write(&f2, vec![2u8; 60]).expect("write f2");
        std::fs::write(&f3, vec![3u8; 90]).expect("write f3");

        let budget = BatchMemoryBudget::new(100);
        let r3 =
            read_picked_file_bounded(&f3, "three.bin".into(), "image/jpeg".into(), 80, &budget)
                .expect("f3 result");
        assert!(matches!(r3, NativePickedMedia::TooLarge { size: 90, .. }));

        let r1 = read_picked_file_bounded(&f1, "one.bin".into(), "image/jpeg".into(), 80, &budget)
            .expect("f1 result");
        assert!(matches!(r1, NativePickedMedia::Read { ref bytes, .. } if bytes.len() == 60));

        let r2 = read_picked_file_bounded(&f2, "two.bin".into(), "image/jpeg".into(), 80, &budget)
            .expect("f2 result");
        assert!(matches!(r2, NativePickedMedia::TooLarge { size: 60, .. }));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn staging_copy_enforces_size_limit_and_refuses_deleting_outside_staging_dir() {
        let dir = std::env::temp_dir().join(format!("oarchat-stage-test-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).expect("create temp dir");
        let small = dir.join("ok.jpg");
        let large = dir.join("big.mp4");
        std::fs::write(&small, vec![0xAB; 512]).expect("write small");
        std::fs::write(&large, vec![0xCD; 2048]).expect("write large");

        // Oversized rejected without leaving staging file behind
        let oversized = copy_file_to_staging_bounded(&large, "mp4", 1024).expect("copy result");
        assert_eq!(oversized, Err(2048));

        // Valid file copied into private staging dir and cleaned up safely
        let (staged, sz) = copy_file_to_staging_bounded(&small, "jpg", 1024)
            .expect("copy io")
            .expect("within cap");
        assert_eq!(sz, 512);
        assert!(staged.exists());
        remove_if_inside_staging(&staged);
        assert!(!staged.exists());

        // Cleanup must NEVER delete files outside the staging directory
        remove_if_inside_staging(&small);
        assert!(small.exists());

        // Defaults keep disk staging enabled
        let defaults = NativeMediaPickerOptions::default();
        assert!(defaults.stage_to_disk);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn dismissal_result_gate_waits_for_both_result_and_uikit_dismissal() {
        // Order A: fast result (e.g. Cancel / cached photo) arrives before UIKit's 350ms
        // dismiss animation completes -> must hold until `mark_dismissed`.
        let mut gate_a = super::DismissalResultGate::new();
        assert_eq!(gate_a.set_result("payload-a"), None);
        assert_eq!(gate_a.mark_dismissed(), Some("payload-a"));
        assert_eq!(gate_a.mark_dismissed(), None);

        // Order B: slow result (e.g. iCloud video export / 48MP JPEG encode) arrives after
        // UIKit dismissal completes -> must fire immediately on `set_result`.
        let mut gate_b = super::DismissalResultGate::new();
        assert_eq!(gate_b.mark_dismissed(), None);
        assert_eq!(gate_b.set_result("payload-b"), Some("payload-b"));
        assert_eq!(gate_b.mark_dismissed(), None);
    }

    #[test]
    fn external_picker_slot_raii_releases_lock_on_drop() {
        use std::sync::atomic::Ordering;
        assert!(!super::EXTERNAL_PICKER_IN_FLIGHT.load(Ordering::Acquire));
        super::EXTERNAL_PICKER_IN_FLIGHT.store(true, Ordering::Release);
        {
            let _slot = super::IosExternalPickerSlot { armed: true };
            assert!(super::EXTERNAL_PICKER_IN_FLIGHT.load(Ordering::Acquire));
        }
        assert!(
            !super::EXTERNAL_PICKER_IN_FLIGHT.load(Ordering::Acquire),
            "dropping armed IosExternalPickerSlot must release EXTERNAL_PICKER_IN_FLIGHT"
        );
    }
}
