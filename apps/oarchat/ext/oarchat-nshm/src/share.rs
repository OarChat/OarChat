//! Pure Rust native Share Sheet & Photos Library bridge for `oarchat-nshm`.
//!
//! - **iOS**: `UIActivityViewController` (system share sheet), `UIDocumentPickerViewController`
//!   (Files export picker), & `PHPhotoLibrary` (`PHAccessLevelAddOnly` + `PHAssetChangeRequest`)
//!   for lossless Photos saving.
//! - **macOS**: `NSSharingServicePicker` (AirDrop / Messages / Notes / Mail).
//! - **Android**: `Intent.ACTION_SEND` chooser & `ClipboardManager` image copy via NSH's
//!   `com.longbridge.nsh.FilesProvider` (`<package>.files`), plus scoped streaming `MediaStore`
//!   (`Images` / `Video` / `Downloads`) with `IS_PENDING` verification and zero storage permission
//!   required on Android 10+ (API 29+).
//! - **Windows / Linux / Web**: Returns [`NativeShareResult::Unavailable`] so
//!   callers cleanly use `nsh_core::open_path` / save dialogs / Web Share / in-app Forward.

use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NativeShareResult {
    /// System share sheet (`UIActivityViewController` / `NSSharingServicePicker` / `ACTION_SEND`)
    /// or native document export picker (`UIDocumentPickerViewController`) presented.
    Presented,
    /// Media file was persisted directly to the device Photos / Gallery library.
    SavedToPhotos,
    /// Document file was persisted directly to the user-visible system Downloads collection.
    SavedToDownloads,
    /// User denied Photos library write permission.
    PermissionDenied,
    /// Another native modal sheet or UIKit transition is already active; callers should
    /// ignore duplicate taps silently rather than showing a false failure toast.
    Busy,
    /// Platform has no native share sheet or Photos library API; caller should fall back gracefully.
    Unavailable,
    /// Native operation attempted but failed with a diagnostic error.
    Failed(String),
}

/// Outcome of launching the Android package installer for a downloaded APK update.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AndroidApkInstallOutcome {
    /// System package installer activity was launched cleanly.
    Launched,
    /// Android 8+ requires the user to enable "Install unknown apps" for OarChat;
    /// the system settings screen for OarChat's package has been opened.
    NeedsUnknownSourcesPermission,
    /// App has no foreground Activity (backgrounded), so launching the installer
    /// would be silently blocked by Android 10+ BAL; caller should retry on user tap.
    DeferredInBackground,
    /// Platform is not Android or `FilesProvider` is unavailable.
    Unavailable,
    /// Launch failed with a diagnostic error message.
    Failed(String),
}

const APK_ZIP_MAGIC: [u8; 4] = [b'P', b'K', 0x03, 0x04];

/// Defense-in-depth boundary check before handing any path to the Android package
/// installer: rejects missing files, symlinks, non-`.apk` extensions, and non-ZIP files.
pub(crate) fn validate_apk_path(path: &Path) -> Result<(), String> {
    use std::io::Read as _;
    let ext_ok = path
        .extension()
        .and_then(|s| s.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("apk"));
    if !ext_ok {
        return Err("file does not have .apk extension".into());
    }
    let meta = std::fs::symlink_metadata(path).map_err(|_| "apk file missing".to_string())?;
    if meta.file_type().is_symlink() {
        return Err("refusing symlink apk path".into());
    }
    if !meta.is_file() {
        return Err("apk path is not a regular file".into());
    }
    let mut f = std::fs::File::open(path).map_err(|e| format!("failed to open apk: {e}"))?;
    let mut magic = [0u8; 4];
    f.read_exact(&mut magic)
        .map_err(|_| "apk file is truncated".to_string())?;
    if magic != APK_ZIP_MAGIC {
        return Err("file is not a valid ZIP/APK archive".into());
    }
    Ok(())
}

/// Public boundary validation before handing any path to the Android package
/// installer: rejects missing files, symlinks, non-`.apk` extensions, and non-ZIP files.
/// Call on a background thread (`blocking(...)`) before dispatching the Activity launch
/// onto the Android UI main thread.
pub fn validate_android_apk_path(path: &Path) -> Result<(), String> {
    validate_apk_path(path)
}

/// Launches the Android system package installer (`Intent.ACTION_VIEW` with
/// `application/vnd.android.package-archive` and `FileProvider` read grant)
/// for an ALREADY-validated APK file.
///
/// MUST be called on the Android UI main thread (`nsh_core::prelude::run_on_main_thread`)
/// while `lifecycle() == Lifecycle::Active`, because `nsh::presenting_activity(env)`
/// reads a thread-local activity pointer only populated on the Android main thread.
pub fn launch_android_apk_installer(path: &Path) -> AndroidApkInstallOutcome {
    #[cfg(target_os = "android")]
    {
        android_impl::install_apk(path)
    }
    #[cfg(not(target_os = "android"))]
    {
        let _ = path;
        AndroidApkInstallOutcome::Unavailable
    }
}

/// Test-only synchronous helper combining [`validate_apk_path`] and
/// [`launch_android_apk_installer`]. Production callers MUST split disk validation
/// (`blocking`) from main-thread Activity launch (`run_on_main_thread`).
#[cfg(test)]
pub fn install_android_apk(path: &Path) -> AndroidApkInstallOutcome {
    if let Err(err) = validate_apk_path(path) {
        return AndroidApkInstallOutcome::Failed(err);
    }
    launch_android_apk_installer(path)
}

/// Presents the platform-native share sheet for a local file on disk (preserving its
/// real filename and extension). Invokes `on_done` on completion or error.
pub fn share_local_file<F>(path: PathBuf, mime: String, on_done: F)
where
    F: FnOnce(NativeShareResult) + Send + 'static,
{
    #[cfg(target_os = "ios")]
    {
        let _ = mime;
        ios_impl::present_share_sheet_with_retry(path, true, on_done);
    }
    #[cfg(target_os = "macos")]
    {
        let _ = mime;
        dispatch2::DispatchQueue::main().exec_async(move || {
            on_done(macos_impl::present_share_picker(&path));
        });
    }
    #[cfg(target_os = "android")]
    {
        std::thread::spawn(move || {
            on_done(android_impl::share_file(&path, &mime));
        });
    }
    #[cfg(not(any(target_os = "ios", target_os = "macos", target_os = "android")))]
    {
        let _ = (path, mime);
        on_done(NativeShareResult::Unavailable);
    }
}

/// Maps a raster image MIME type to the corresponding Apple Uniform Type
/// Identifier (`NSPasteboard` / `UIPasteboard`).
pub fn apple_clipboard_uti_for_mime(mime: &str) -> Option<&'static str> {
    match mime.trim().to_ascii_lowercase().as_str() {
        "image/png" => Some("public.png"),
        "image/jpeg" | "image/jpg" => Some("public.jpeg"),
        "image/gif" => Some("com.compuserve.gif"),
        "image/webp" => Some("org.webmproject.webp"),
        "image/bmp" => Some("com.microsoft.bmp"),
        "image/tiff" => Some("public.tiff"),
        "image/heic" => Some("public.heic"),
        "image/heif" => Some("public.heif"),
        _ => None,
    }
}

/// Sniffs a verified raster image MIME type strictly from `bytes` magic headers.
/// Never trusts caller-supplied MIME hints; returns `None` for empty, corrupt,
/// SVG, HTML, or unrecognized payloads.
pub fn detect_clipboard_raster_mime(bytes: &[u8]) -> Option<&'static str> {
    if let Some(mime) = oarchat_ui::detect_safe_raster_image_mime(bytes) {
        return Some(mime);
    }
    // BMP: "BM" + 14-byte file header + known DIB header size (12/40/52/56/64/108/124).
    if bytes.len() >= 18
        && &bytes[..2] == b"BM"
        && matches!(
            u32::from_le_bytes([bytes[14], bytes[15], bytes[16], bytes[17]]),
            12 | 40 | 52 | 56 | 64 | 108 | 124
        )
    {
        return Some("image/bmp");
    }
    // TIFF: little-endian ("II*\0") or big-endian ("MM\0*") with >= 8-byte header.
    if bytes.len() >= 8 && (&bytes[..4] == b"II*\x00" || &bytes[..4] == b"MM\x00*") {
        return Some("image/tiff");
    }
    // HEIC / HEIF: ISO BMFF `ftyp` box with valid box size and HEIF/HEIC major brand.
    if bytes.len() >= 12 && &bytes[4..8] == b"ftyp" {
        let box_size = u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
        if box_size >= 12 {
            match &bytes[8..12] {
                b"heic" | b"heix" | b"hevc" | b"hevx" | b"heim" | b"heis" => {
                    return Some("image/heic");
                }
                b"mif1" | b"msf1" => return Some("image/heif"),
                _ => {}
            }
        }
    }
    None
}

/// Verified gallery media classification derived strictly from file content magic bytes
/// (never trusting caller-supplied MIME hints or filenames).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VerifiedGalleryMedia {
    pub mime: &'static str,
    pub is_video: bool,
    pub default_ext: &'static str,
}

/// Detects a safe, supported gallery image or video format strictly from leading file bytes.
pub fn detect_verified_gallery_media_from_bytes(bytes: &[u8]) -> Option<VerifiedGalleryMedia> {
    if bytes.is_empty() {
        return None;
    }
    if let Some(mime) = detect_clipboard_raster_mime(bytes) {
        let default_ext = match mime {
            "image/png" => "png",
            "image/jpeg" => "jpg",
            "image/gif" => "gif",
            "image/webp" => "webp",
            "image/bmp" => "bmp",
            "image/tiff" => "tiff",
            "image/heic" => "heic",
            "image/heif" => "heif",
            _ => "png",
        };
        return Some(VerifiedGalleryMedia {
            mime,
            is_video: false,
            default_ext,
        });
    }
    // ISO BMFF (`ftyp` box): AVIF image or MP4/MOV/3GPP2 video.
    if bytes.len() >= 12 && &bytes[4..8] == b"ftyp" {
        let box_size = u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
        if box_size >= 12 {
            match &bytes[8..12] {
                b"avif" | b"avis" => {
                    return Some(VerifiedGalleryMedia {
                        mime: "image/avif",
                        is_video: false,
                        default_ext: "avif",
                    });
                }
                b"qt  " => {
                    return Some(VerifiedGalleryMedia {
                        mime: "video/quicktime",
                        is_video: true,
                        default_ext: "mov",
                    });
                }
                b"3g2a" | b"3g2b" | b"3g2c" => {
                    return Some(VerifiedGalleryMedia {
                        mime: "video/3gpp2",
                        is_video: true,
                        default_ext: "3g2",
                    });
                }
                b"isom" | b"iso2" | b"iso5" | b"iso6" | b"mp41" | b"mp42" | b"mp71" | b"M4V "
                | b"M4VH" | b"M4VP" | b"f4v " | b"avc1" | b"hev1" | b"hvc1" | b"dash" | b"msdh"
                | b"msix" | b"3gp4" | b"3gp5" | b"3gp6" => {
                    return Some(VerifiedGalleryMedia {
                        mime: "video/mp4",
                        is_video: true,
                        default_ext: "mp4",
                    });
                }
                _ => {}
            }
        }
    }
    // EBML container (WebM / Matroska video).
    if bytes.len() >= 4 && bytes.starts_with(&[0x1A, 0x45, 0xDF, 0xA3]) {
        let head = &bytes[..bytes.len().min(64)];
        if head.windows(4).any(|w| w == b"webm") {
            return Some(VerifiedGalleryMedia {
                mime: "video/webm",
                is_video: true,
                default_ext: "webm",
            });
        }
        if head.windows(8).any(|w| w == b"matroska") {
            return Some(VerifiedGalleryMedia {
                mime: "video/x-matroska",
                is_video: true,
                default_ext: "mkv",
            });
        }
    }
    // RIFF AVI video.
    if bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"AVI " {
        return Some(VerifiedGalleryMedia {
            mime: "video/x-msvideo",
            is_video: true,
            default_ext: "avi",
        });
    }
    // FLV video.
    if bytes.len() >= 4 && bytes.starts_with(b"FLV\x01") {
        return Some(VerifiedGalleryMedia {
            mime: "video/x-flv",
            is_video: true,
            default_ext: "flv",
        });
    }
    // ASF / WMV video.
    if bytes.len() >= 16
        && bytes.starts_with(&[
            0x30, 0x26, 0xB2, 0x75, 0x8E, 0x66, 0xCF, 0x11, 0xA6, 0xD9, 0x00, 0xAA, 0x00, 0x62,
            0xCE, 0x6C,
        ])
    {
        return Some(VerifiedGalleryMedia {
            mime: "video/x-ms-wmv",
            is_video: true,
            default_ext: "wmv",
        });
    }
    None
}

/// Strips ASCII/Unicode control chars, Bidi override controls, path separators,
/// and traversal segments from a user-visible download filename (S6-5).
pub fn sanitize_public_download_display_name(raw: &str) -> String {
    let no_ctrl: String = raw
        .chars()
        .filter(|&c| {
            !c.is_control()
                && !matches!(
                    c,
                    '\u{061C}'
                        | '\u{200E}'
                        | '\u{200F}'
                        | '\u{202A}'..='\u{202E}'
                        | '\u{2066}'..='\u{2069}'
                        | '\u{FEFF}'
                )
        })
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
    cleaned.chars().take(180).collect()
}

/// Probes a local file before MediaStore/Photos insertion: rejects symlinks, non-regular
/// files, empty files, unsupported/non-media payloads, and mismatches between detected
/// media kind (image vs video) and `expected_is_video` (F-d74d400aa7).
pub fn probe_verified_gallery_media_file(
    path: &Path,
    expected_is_video: bool,
) -> Result<VerifiedGalleryMedia, String> {
    use std::io::Read as _;
    let meta = std::fs::symlink_metadata(path)
        .map_err(|_| "failed to inspect local media file".to_string())?;
    if meta.file_type().is_symlink() || !meta.is_file() {
        return Err("refusing non-regular media file".into());
    }
    let mut f =
        std::fs::File::open(path).map_err(|_| "failed to open local media file".to_string())?;
    let mut head = [0u8; 64];
    let mut read_len = 0usize;
    while read_len < head.len() {
        match f.read(&mut head[read_len..]) {
            Ok(0) => break,
            Ok(n) => read_len += n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => return Err("failed to read local media header".into()),
        }
    }
    if read_len == 0 {
        return Err("empty local media file".into());
    }
    let verified = detect_verified_gallery_media_from_bytes(&head[..read_len])
        .ok_or_else(|| "unsupported or unverified media content".to_string())?;
    if verified.is_video != expected_is_video {
        return Err("detected media kind does not match requested gallery collection".into());
    }
    Ok(verified)
}

#[cfg(any(target_os = "android", test))]
fn build_verified_gallery_display_name(path: &Path, media: VerifiedGalleryMedia) -> String {
    let raw = path
        .file_name()
        .and_then(|s| s.to_str())
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let fallback = if media.is_video {
        format!("oarchat-video.{}", media.default_ext)
    } else {
        format!("oarchat-image.{}", media.default_ext)
    };
    let Some(name) = raw else {
        return fallback;
    };
    let stem = Path::new(name)
        .file_stem()
        .and_then(|s| s.to_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(if media.is_video {
            "oarchat-video"
        } else {
            "oarchat-image"
        });
    format!("{stem}.{}", media.default_ext)
}

#[cfg(any(target_os = "macos", target_os = "ios", test))]
fn resolve_verified_apple_clipboard_uti(bytes: &[u8]) -> Result<&'static str, String> {
    if bytes.is_empty() {
        return Err("empty clipboard image payload".into());
    }
    let Some(verified_mime) = detect_clipboard_raster_mime(bytes) else {
        return Err("unverified or unsupported clipboard image payload".into());
    };
    apple_clipboard_uti_for_mime(verified_mime)
        .ok_or_else(|| format!("unsupported clipboard image mime: {verified_mime}"))
}

/// Writes raw raster image bytes directly to the native Apple system pasteboard
/// (`NSPasteboard` on macOS, `UIPasteboard` on iOS) without Base64 round-trips
/// or blocking main-thread uncompressed TIFF re-encoding.
///
/// The payload's image format is verified strictly from magic bytes — the
/// caller-supplied `mime` hint is never trusted as a fallback.
///
/// Returns `Presented` when the OS confirmed the clipboard write, `Unavailable`
/// on non-Apple targets (callers fall back to Android `FileProvider` or
/// `nsh_core::set_clipboard_image`), or `Failed`.
pub fn copy_image_bytes_to_clipboard<F>(bytes: Vec<u8>, mime: String, on_done: F)
where
    F: FnOnce(NativeShareResult) + Send + 'static,
{
    #[cfg(target_os = "macos")]
    {
        let _ = mime;
        let uti = match resolve_verified_apple_clipboard_uti(&bytes) {
            Ok(uti) => uti,
            Err(err) => {
                on_done(NativeShareResult::Failed(err));
                return;
            }
        };
        dispatch2::DispatchQueue::main().exec_async(move || {
            on_done(macos_impl::copy_verified_image_bytes_to_clipboard(
                &bytes, uti,
            ));
        });
    }
    #[cfg(target_os = "ios")]
    {
        let _ = mime;
        let uti = match resolve_verified_apple_clipboard_uti(&bytes) {
            Ok(uti) => uti,
            Err(err) => {
                on_done(NativeShareResult::Failed(err));
                return;
            }
        };
        dispatch2::DispatchQueue::main().exec_async(move || {
            on_done(ios_impl::copy_verified_image_bytes_to_clipboard(
                &bytes, uti,
            ));
        });
    }
    #[cfg(not(any(target_os = "macos", target_os = "ios")))]
    {
        let _ = (bytes, mime);
        on_done(NativeShareResult::Unavailable);
    }
}

/// Copies a local image file on disk to the native system clipboard on platforms
/// where NSH's built-in `set_clipboard_image` is not yet wired (Android via
/// `FileProvider` + `ClipData.newUri` + `ClipboardManager.setPrimaryClip`).
/// Returns `Presented` when the OS confirmed clipboard write, `Unavailable` on
/// platforms that should use `nsh_core::set_clipboard_image`, or `Failed`.
pub fn copy_local_image_to_clipboard<F>(path: PathBuf, on_done: F)
where
    F: FnOnce(NativeShareResult) + Send + 'static,
{
    #[cfg(target_os = "android")]
    {
        // Android `ClipboardManager` constructs an internal `Handler` requiring a `Looper`
        // (crashes on raw `std::thread::spawn` threads on minSdk 26+). Dispatch onto the
        // Android main thread asynchronously and forward the result without blocking UI.
        nsh_core::prelude::spawn(async move {
            let res = nsh_core::prelude::run_on_main_thread(move || {
                android_impl::copy_image_to_clipboard(&path)
            })
            .await
            .unwrap_or(NativeShareResult::Unavailable);
            on_done(res);
        });
    }
    #[cfg(not(target_os = "android"))]
    {
        let _ = path;
        on_done(NativeShareResult::Unavailable);
    }
}

/// Saves an image or video file directly to the system Photos / Gallery library.
pub fn save_media_to_photos<F>(path: PathBuf, mime: String, is_video: bool, on_done: F)
where
    F: FnOnce(NativeShareResult) + Send + 'static,
{
    #[cfg(target_os = "ios")]
    {
        let _ = mime;
        ios_impl::save_to_photo_library(path, is_video, on_done);
    }
    #[cfg(target_os = "android")]
    {
        std::thread::spawn(move || {
            on_done(android_impl::save_to_media_store(&path, &mime, is_video));
        });
    }
    #[cfg(not(any(target_os = "ios", target_os = "android")))]
    {
        let _ = (path, mime, is_video);
        on_done(NativeShareResult::Unavailable);
    }
}

/// Exports a local document/file to a user-accessible location on mobile:
/// - **Android (API 29+)**: streams directly into public `MediaStore.Downloads` (`Download/OarChat`)
///   and returns `SavedToDownloads` once `IS_PENDING` is cleared.
/// - **Android (API 26–28)**: presents the system `ACTION_SEND` chooser via `FilesProvider`
///   and returns `Presented`.
/// - **iOS**: presents `UIDocumentPickerViewController` in export (`asCopy = true`) mode so the
///   user can save directly into the system Files app / iCloud Drive, returning `Presented`.
pub fn export_document_to_user<F>(path: PathBuf, display_name: String, mime: String, on_done: F)
where
    F: FnOnce(NativeShareResult) + Send + 'static,
{
    #[cfg(target_os = "ios")]
    {
        let _ = (display_name, mime);
        ios_impl::present_document_export_picker_with_retry(path, true, on_done);
    }
    #[cfg(target_os = "android")]
    {
        std::thread::spawn(move || {
            on_done(android_impl::save_to_public_downloads(
                &path,
                &display_name,
                &mime,
            ));
        });
    }
    #[cfg(not(any(target_os = "ios", target_os = "android")))]
    {
        let _ = (path, display_name, mime);
        on_done(NativeShareResult::Unavailable);
    }
}

#[cfg(any(target_os = "ios", target_os = "macos"))]
pub(crate) mod apple_helpers {
    use objc2::{
        msg_send,
        rc::Retained,
        runtime::{AnyClass, AnyObject},
    };
    use std::ffi::CString;
    use std::path::Path;

    pub(crate) unsafe fn nsstring_from_str(s: &str) -> Option<Retained<AnyObject>> {
        let cls = AnyClass::get(c"NSString")?;
        let cstr = CString::new(s).ok()?;
        unsafe { msg_send![cls, stringWithUTF8String: cstr.as_ptr()] }
    }

    pub(super) unsafe fn nsurl_file_url(path: &Path) -> Option<Retained<AnyObject>> {
        let cls = AnyClass::get(c"NSURL")?;
        let path_str = path.to_str()?;
        let ns_path = unsafe { nsstring_from_str(path_str)? };
        unsafe { msg_send![cls, fileURLWithPath: &*ns_path] }
    }

    pub(super) unsafe fn nsarray_single(obj: &AnyObject) -> Option<Retained<AnyObject>> {
        let cls = AnyClass::get(c"NSArray")?;
        unsafe { msg_send![cls, arrayWithObject: obj] }
    }

    pub(super) unsafe fn nsdata_from_bytes(bytes: &[u8]) -> Option<Retained<AnyObject>> {
        let cls = AnyClass::get(c"NSData")?;
        unsafe {
            msg_send![
                cls,
                dataWithBytes: bytes.as_ptr() as *const std::ffi::c_void,
                length: bytes.len()
            ]
        }
    }
}

#[cfg_attr(not(target_os = "ios"), allow(dead_code))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum IosPresentationReadiness {
    Ready,
    Busy,
}

#[cfg_attr(not(target_os = "ios"), allow(dead_code))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct IosPresentationSnapshot {
    pub has_window: bool,
    pub has_presented: bool,
    pub root_being_presented: bool,
    pub root_being_dismissed: bool,
    pub root_has_transition_coordinator: bool,
    pub nav_has_transition_coordinator: bool,
}

#[cfg_attr(not(target_os = "ios"), allow(dead_code))]
pub(crate) const fn evaluate_ios_presentation_readiness(
    snap: IosPresentationSnapshot,
) -> IosPresentationReadiness {
    if snap.has_window
        && !snap.has_presented
        && !snap.root_being_presented
        && !snap.root_being_dismissed
        && !snap.root_has_transition_coordinator
        && !snap.nav_has_transition_coordinator
    {
        IosPresentationReadiness::Ready
    } else {
        IosPresentationReadiness::Busy
    }
}

#[cfg_attr(not(target_os = "ios"), allow(dead_code))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum IosOrphanRecovery {
    None,
    ResetRootTransform,
    DismissZombiePresented,
}

#[cfg_attr(not(target_os = "ios"), allow(dead_code))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct IosOrphanCheckSnapshot {
    pub app_active: bool,
    pub has_presented: bool,
    pub root_transitioning: bool,
    pub root_being_presented: bool,
    pub root_being_dismissed: bool,
    pub root_view_transformed: bool,
    pub root_view_dimmed: bool,
    pub root_view_interactive: bool,
    pub presented_being_presented: bool,
    pub presented_being_dismissed: bool,
    pub presented_transitioning: bool,
    pub presented_view_visible: bool,
}

#[cfg_attr(not(target_os = "ios"), allow(dead_code))]
pub(crate) const fn evaluate_ios_orphan_recovery(
    snap: IosOrphanCheckSnapshot,
) -> IosOrphanRecovery {
    if !snap.app_active
        || snap.root_transitioning
        || snap.root_being_presented
        || snap.root_being_dismissed
    {
        return IosOrphanRecovery::None;
    }
    if snap.has_presented {
        if !snap.presented_being_presented
            && !snap.presented_being_dismissed
            && !snap.presented_transitioning
            && !snap.presented_view_visible
        {
            IosOrphanRecovery::DismissZombiePresented
        } else {
            IosOrphanRecovery::None
        }
    } else if snap.root_view_transformed || snap.root_view_dimmed || !snap.root_view_interactive {
        IosOrphanRecovery::ResetRootTransform
    } else {
        IosOrphanRecovery::None
    }
}

#[cfg(target_os = "ios")]
pub(crate) mod ios_impl {
    use super::{
        IosOrphanCheckSnapshot, IosOrphanRecovery, IosPresentationReadiness,
        IosPresentationSnapshot, NativeShareResult, apple_helpers, evaluate_ios_orphan_recovery,
        evaluate_ios_presentation_readiness,
    };
    use block2::RcBlock;
    use objc2::{
        msg_send,
        rc::{Allocated, Retained},
        runtime::{AnyClass, AnyObject, Bool},
    };
    use objc2_core_foundation::{CGAffineTransform, CGFloat, CGPoint, CGRect, CGSize};
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex};

    #[link(name = "Photos", kind = "framework")]
    #[link(name = "UIKit", kind = "framework")]
    unsafe extern "C" {}

    pub(crate) unsafe fn active_window() -> Option<Retained<AnyObject>> {
        let app_cls = AnyClass::get(c"UIApplication")?;
        let app: Option<Retained<AnyObject>> = unsafe { msg_send![app_cls, sharedApplication] };
        let app = app?;
        let ws_cls = AnyClass::get(c"UIWindowScene");
        let scenes_set: Option<Retained<AnyObject>> = unsafe { msg_send![&*app, connectedScenes] };
        let mut chosen_win: Option<Retained<AnyObject>> = None;
        if let (Some(ws_cls), Some(scenes_set)) = (ws_cls, scenes_set) {
            let scenes: Option<Retained<AnyObject>> =
                unsafe { msg_send![&*scenes_set, allObjects] };
            if let Some(scenes) = scenes {
                let s_count: usize = unsafe { msg_send![&*scenes, count] };
                for si in 0..s_count {
                    let Some(scene): Option<Retained<AnyObject>> =
                        (unsafe { msg_send![&*scenes, objectAtIndex: si] })
                    else {
                        continue;
                    };
                    let is_ws: Bool = unsafe { msg_send![&*scene, isKindOfClass: ws_cls] };
                    if !is_ws.as_bool() {
                        continue;
                    }
                    let state: isize = unsafe { msg_send![&*scene, activationState] };
                    let Some(windows): Option<Retained<AnyObject>> =
                        (unsafe { msg_send![&*scene, windows] })
                    else {
                        continue;
                    };
                    let w_count: usize = unsafe { msg_send![&*windows, count] };
                    for wi in 0..w_count {
                        let Some(win): Option<Retained<AnyObject>> =
                            (unsafe { msg_send![&*windows, objectAtIndex: wi] })
                        else {
                            continue;
                        };
                        let hidden: Bool = unsafe { msg_send![&*win, isHidden] };
                        if hidden.as_bool() {
                            continue;
                        }
                        let is_key: Bool = unsafe { msg_send![&*win, isKeyWindow] };
                        if is_key.as_bool() && state == 0 {
                            chosen_win = Some(win);
                            break;
                        }
                        if is_key.as_bool() || chosen_win.is_none() {
                            chosen_win = Some(win);
                        }
                    }
                    if chosen_win.is_some() && state == 0 {
                        break;
                    }
                }
            }
        }
        chosen_win.or_else(|| unsafe { msg_send![&*app, keyWindow] })
    }

    pub(crate) unsafe fn has_transitioning_nav_child(
        vc: &AnyObject,
        nav_cls: &AnyClass,
        depth: usize,
    ) -> bool {
        if depth == 0 {
            return false;
        }
        let is_nav: Bool = unsafe { msg_send![vc, isKindOfClass: nav_cls] };
        if is_nav.as_bool() {
            let coord: Option<Retained<AnyObject>> =
                unsafe { msg_send![vc, transitionCoordinator] };
            if coord.is_some() {
                return true;
            }
        }
        let children: Option<Retained<AnyObject>> = unsafe { msg_send![vc, childViewControllers] };
        if let Some(children) = children {
            let count: usize = unsafe { msg_send![&*children, count] };
            for i in 0..count {
                let child: Option<Retained<AnyObject>> =
                    unsafe { msg_send![&*children, objectAtIndex: i] };
                if let Some(child) = child
                    && unsafe { has_transitioning_nav_child(&child, nav_cls, depth - 1) }
                {
                    return true;
                }
            }
        }
        false
    }

    pub(crate) enum RootPresentationTarget {
        Ready(Retained<AnyObject>),
        Busy,
        Unavailable,
    }

    /// Returns the active window's `rootViewController` ONLY when it is attached to a window,
    /// has NO presented view controller (whether presenting, open, or dismissing), and neither
    /// the root nor any descendant `UINavigationController` is in an active transition.
    ///
    /// OarChat renders all in-app overlays inside NSH's root surface rather than nested UIKit
    /// modals, so any existing `root.presentedViewController` is already a native system sheet
    /// (`PHPickerViewController`, `UIDocumentPickerViewController`, `UIActivityViewController`,
    /// `UIImagePickerController`, or `UIAlertController`). Never stack a second system sheet on
    /// top of or concurrently with an active/dismissing sheet, which can desynchronize UIKit's
    /// `_UISheetPresentationController` and freeze the scaled/dimmed root card.
    /// Checks UIKit's `rootViewController` readiness without consulting `NATIVE_PICKER_PRESENTATION_LOCK`
    /// (for callers in `media_picker` that already own `NATIVE_PICKER_PRESENTATION_LOCK`).
    pub(crate) unsafe fn root_vc_for_presentation_raw() -> RootPresentationTarget {
        let Some(win) = (unsafe { active_window() }) else {
            return RootPresentationTarget::Unavailable;
        };
        let root: Option<Retained<AnyObject>> = unsafe { msg_send![&*win, rootViewController] };
        let Some(root) = root else {
            return RootPresentationTarget::Unavailable;
        };
        let view: Option<Retained<AnyObject>> = unsafe { msg_send![&*root, viewIfLoaded] };
        let has_window = view.is_some_and(|v| {
            let w: Option<Retained<AnyObject>> = unsafe { msg_send![&*v, window] };
            w.is_some()
        });
        let presented: Option<Retained<AnyObject>> =
            unsafe { msg_send![&*root, presentedViewController] };
        let root_being_presented: Bool = unsafe { msg_send![&*root, isBeingPresented] };
        let root_being_dismissed: Bool = unsafe { msg_send![&*root, isBeingDismissed] };
        let root_coord: Option<Retained<AnyObject>> =
            unsafe { msg_send![&*root, transitionCoordinator] };
        let nav_transitioning = AnyClass::get(c"UINavigationController")
            .is_some_and(|nav_cls| unsafe { has_transitioning_nav_child(&root, nav_cls, 16) });
        let readiness = evaluate_ios_presentation_readiness(IosPresentationSnapshot {
            has_window,
            has_presented: presented.is_some() || crate::auth_session::is_ios_auth_session_active(),
            root_being_presented: root_being_presented.as_bool(),
            root_being_dismissed: root_being_dismissed.as_bool(),
            root_has_transition_coordinator: root_coord.is_some(),
            nav_has_transition_coordinator: nav_transitioning,
        });
        match readiness {
            IosPresentationReadiness::Ready => RootPresentationTarget::Ready(root),
            IosPresentationReadiness::Busy => RootPresentationTarget::Busy,
        }
    }

    pub(crate) unsafe fn root_vc_for_presentation() -> RootPresentationTarget {
        if crate::media_picker::is_ios_picker_lock_held()
            || crate::auth_session::is_ios_auth_session_active()
        {
            return RootPresentationTarget::Busy;
        }
        unsafe { root_vc_for_presentation_raw() }
    }

    fn is_non_identity_transform(t: CGAffineTransform) -> bool {
        (t.a - 1.0).abs() > 0.005
            || t.b.abs() > 0.005
            || t.c.abs() > 0.005
            || (t.d - 1.0).abs() > 0.005
            || t.tx.abs() > 0.5
            || t.ty.abs() > 0.5
    }

    unsafe fn reset_root_view_presentation_artifacts(root: &AnyObject) {
        let view: Option<Retained<AnyObject>> = unsafe { msg_send![root, viewIfLoaded] };
        if let Some(view) = view {
            let identity = CGAffineTransform {
                a: 1.0,
                b: 0.0,
                c: 0.0,
                d: 1.0,
                tx: 0.0,
                ty: 0.0,
            };
            let _: () = unsafe { msg_send![&*view, setTransform: identity] };
            let _: () = unsafe { msg_send![&*view, setAlpha: 1.0 as CGFloat] };
            let _: () = unsafe { msg_send![&*view, setUserInteractionEnabled: Bool::YES] };
            let layer: Option<Retained<AnyObject>> = unsafe { msg_send![&*view, layer] };
            if let Some(layer) = layer {
                let _: () = unsafe { msg_send![&*layer, setCornerRadius: 0.0 as CGFloat] };
            }
        }
        let _: () = unsafe { msg_send![root, setNeedsStatusBarAppearanceUpdate] };
    }

    /// Conservatively heals an orphaned iOS modal presentation state when the app returns to
    /// the foreground (e.g., if an out-of-process `PHPickerViewController` /
    /// `UIDocumentPickerViewController` extension crashed or a transition left `RootController`
    /// scaled/dimmed with no visible sheet on screen). Never touches any live visible sheet or
    /// active UIKit transition.
    pub(crate) fn recover_orphaned_presentation_on_main() {
        let Some(app_cls) = AnyClass::get(c"UIApplication") else {
            return;
        };
        let app: Option<Retained<AnyObject>> = unsafe { msg_send![app_cls, sharedApplication] };
        let Some(app) = app else {
            return;
        };
        // UIApplicationStateActive = 0
        let app_state: isize = unsafe { msg_send![&*app, applicationState] };
        let app_active = app_state == 0;
        let Some(win) = (unsafe { active_window() }) else {
            return;
        };
        let root: Option<Retained<AnyObject>> = unsafe { msg_send![&*win, rootViewController] };
        let Some(root) = root else {
            return;
        };
        let root_coord: Option<Retained<AnyObject>> =
            unsafe { msg_send![&*root, transitionCoordinator] };
        let root_being_presented: Bool = unsafe { msg_send![&*root, isBeingPresented] };
        let root_being_dismissed: Bool = unsafe { msg_send![&*root, isBeingDismissed] };
        let root_view: Option<Retained<AnyObject>> = unsafe { msg_send![&*root, viewIfLoaded] };
        let (root_view_transformed, root_view_dimmed, root_view_interactive) = match root_view {
            Some(ref v) => {
                let t: CGAffineTransform = unsafe { msg_send![&**v, transform] };
                let alpha: CGFloat = unsafe { msg_send![&**v, alpha] };
                let interactive: Bool = unsafe { msg_send![&**v, isUserInteractionEnabled] };
                (
                    is_non_identity_transform(t),
                    alpha < 0.99,
                    interactive.as_bool(),
                )
            }
            None => (false, false, true),
        };
        let presented: Option<Retained<AnyObject>> =
            unsafe { msg_send![&*root, presentedViewController] };
        let (
            presented_being_presented,
            presented_being_dismissed,
            presented_transitioning,
            presented_view_visible,
        ) = match presented {
            Some(ref p) => {
                let bp: Bool = unsafe { msg_send![&**p, isBeingPresented] };
                let bd: Bool = unsafe { msg_send![&**p, isBeingDismissed] };
                let coord: Option<Retained<AnyObject>> =
                    unsafe { msg_send![&**p, transitionCoordinator] };
                let pview: Option<Retained<AnyObject>> = unsafe { msg_send![&**p, viewIfLoaded] };
                let visible = pview.is_some_and(|v| {
                    let vw: Option<Retained<AnyObject>> = unsafe { msg_send![&*v, window] };
                    let hidden: Bool = unsafe { msg_send![&*v, isHidden] };
                    let alpha: CGFloat = unsafe { msg_send![&*v, alpha] };
                    let frame: CGRect = unsafe { msg_send![&*v, frame] };
                    vw.is_some()
                        && !hidden.as_bool()
                        && alpha >= 0.01
                        && frame.size.width >= 1.0
                        && frame.size.height >= 1.0
                });
                (bp.as_bool(), bd.as_bool(), coord.is_some(), visible)
            }
            None => (false, false, false, false),
        };

        let action = evaluate_ios_orphan_recovery(IosOrphanCheckSnapshot {
            app_active,
            has_presented: presented.is_some(),
            root_transitioning: root_coord.is_some(),
            root_being_presented: root_being_presented.as_bool(),
            root_being_dismissed: root_being_dismissed.as_bool(),
            root_view_transformed,
            root_view_dimmed,
            root_view_interactive,
            presented_being_presented,
            presented_being_dismissed,
            presented_transitioning,
            presented_view_visible,
        });
        match action {
            IosOrphanRecovery::None => {}
            IosOrphanRecovery::ResetRootTransform => {
                eprintln!(
                    "[oarchat-nshm] recovering stale iOS root presentation transform/dimming state"
                );
                unsafe { reset_root_view_presentation_artifacts(&root) };
                crate::media_picker::clear_stale_ios_picker_state_on_main();
            }
            IosOrphanRecovery::DismissZombiePresented => {
                eprintln!(
                    "[oarchat-nshm] dismissing orphaned invisible iOS presentedViewController to unfreeze root"
                );
                let done = RcBlock::new(move || {
                    if let Some(win) = unsafe { active_window() } {
                        let root: Option<Retained<AnyObject>> =
                            unsafe { msg_send![&*win, rootViewController] };
                        if let Some(root) = root {
                            unsafe { reset_root_view_presentation_artifacts(&root) };
                        }
                    }
                    crate::media_picker::clear_stale_ios_picker_state_on_main();
                });
                let _: () = unsafe {
                    msg_send![
                        &*root,
                        dismissViewControllerAnimated: Bool::NO,
                        completion: &*done
                    ]
                };
            }
        }
    }

    /// Waits on the main queue until any active `presentedViewController` or modal dismissal
    /// transition on `rootViewController` has fully finished (or `retries_left` expires, max
    /// ~1.2s) before invoking `on_done`. Used after external pickers (`UIDocumentPickerViewController`)
    /// so `NativePickerGuard` / `IosExternalPickerSlot` never release mid-animation.
    pub(crate) fn wait_until_presentation_settled_on_main(
        retries_left: u8,
        on_done: Arc<Mutex<Option<Box<dyn FnOnce() + Send + 'static>>>>,
    ) {
        let finish = |cb_arc: &Arc<Mutex<Option<Box<dyn FnOnce() + Send + 'static>>>>| {
            if let Some(cb) = cb_arc.lock().unwrap_or_else(|e| e.into_inner()).take() {
                cb();
            }
        };
        let Some(win) = (unsafe { active_window() }) else {
            finish(&on_done);
            return;
        };
        let root: Option<Retained<AnyObject>> = unsafe { msg_send![&*win, rootViewController] };
        let Some(root) = root else {
            finish(&on_done);
            return;
        };
        let presented: Option<Retained<AnyObject>> =
            unsafe { msg_send![&*root, presentedViewController] };
        let root_being_dismissed: Bool = unsafe { msg_send![&*root, isBeingDismissed] };
        let root_coord: Option<Retained<AnyObject>> =
            unsafe { msg_send![&*root, transitionCoordinator] };
        let still_settling =
            presented.is_some() || root_being_dismissed.as_bool() || root_coord.is_some();
        if !still_settling || retries_left == 0 {
            finish(&on_done);
            return;
        }
        let coord = presented
            .as_deref()
            .and_then(|p| {
                let c: Option<Retained<AnyObject>> = unsafe { msg_send![p, transitionCoordinator] };
                c
            })
            .or(root_coord);
        if let Some(coord) = coord {
            let nil_anim: *const AnyObject = std::ptr::null();
            let cb_wait = on_done.clone();
            let wait = RcBlock::new(move |_ctx: *mut AnyObject| {
                let cb_inner = cb_wait.clone();
                dispatch2::DispatchQueue::main().exec_async(move || {
                    wait_until_presentation_settled_on_main(retries_left - 1, cb_inner);
                });
            });
            let scheduled: Bool = unsafe {
                msg_send![
                    &*coord,
                    animateAlongsideTransition: nil_anim,
                    completion: &*wait
                ]
            };
            if scheduled.as_bool() {
                return;
            }
        }
        let when = dispatch2::DispatchTime::NOW.time(120_000_000);
        let _ = dispatch2::DispatchQueue::main().after(when, move || {
            wait_until_presentation_settled_on_main(retries_left - 1, on_done);
        });
    }

    pub(super) fn present_share_sheet_with_retry<F>(path: PathBuf, allow_retry: bool, on_done: F)
    where
        F: FnOnce(NativeShareResult) + Send + 'static,
    {
        let retries_left: u8 = if allow_retry { 3 } else { 0 };
        present_share_sheet_with_retries(path, retries_left, on_done);
    }

    fn present_share_sheet_with_retries<F>(path: PathBuf, retries_left: u8, on_done: F)
    where
        F: FnOnce(NativeShareResult) + Send + 'static,
    {
        dispatch2::DispatchQueue::main().exec_async(move || match try_present_share_sheet(&path) {
            Ok(res) => on_done(res),
            Err(()) if retries_left > 0 => {
                let when = dispatch2::DispatchTime::NOW.time(220_000_000);
                let _ = dispatch2::DispatchQueue::main().after(when, move || {
                    present_share_sheet_with_retries(path, retries_left - 1, on_done);
                });
            }
            Err(()) => on_done(NativeShareResult::Busy),
        });
    }

    fn try_present_share_sheet(path: &Path) -> Result<NativeShareResult, ()> {
        if !path.exists() {
            return Ok(NativeShareResult::Failed(
                "share file missing on disk".into(),
            ));
        }
        let top_vc = match unsafe { root_vc_for_presentation() } {
            RootPresentationTarget::Ready(vc) => vc,
            RootPresentationTarget::Busy => return Err(()),
            RootPresentationTarget::Unavailable => return Ok(NativeShareResult::Unavailable),
        };
        let Some(url) = (unsafe { apple_helpers::nsurl_file_url(path) }) else {
            return Ok(NativeShareResult::Failed("invalid file URL".into()));
        };
        let Some(items) = (unsafe { apple_helpers::nsarray_single(&url) }) else {
            return Ok(NativeShareResult::Failed(
                "failed to construct NSArray".into(),
            ));
        };
        let Some(avc_cls) = AnyClass::get(c"UIActivityViewController") else {
            return Ok(NativeShareResult::Unavailable);
        };
        let alloc: Allocated<AnyObject> = unsafe { msg_send![avc_cls, alloc] };
        let null_acts: *const AnyObject = std::ptr::null();
        let avc: Option<Retained<AnyObject>> = unsafe {
            msg_send![alloc, initWithActivityItems: &*items, applicationActivities: null_acts]
        };
        let Some(avc) = avc else {
            return Ok(NativeShareResult::Failed(
                "UIActivityViewController init returned nil".into(),
            ));
        };

        // Configure popover anchor for iPadOS so presentation never raises NSGenericException.
        let popover: Option<Retained<AnyObject>> =
            unsafe { msg_send![&*avc, popoverPresentationController] };
        if let Some(pop) = popover {
            let view: Option<Retained<AnyObject>> = unsafe { msg_send![&*top_vc, view] };
            if let Some(view) = view {
                let bounds: CGRect = unsafe { msg_send![&*view, bounds] };
                let rect = CGRect::new(
                    CGPoint::new(bounds.size.width * 0.5, bounds.size.height * 0.5),
                    CGSize::new(1.0, 1.0),
                );
                let _: () = unsafe { msg_send![&*pop, setSourceView: &*view] };
                let _: () = unsafe { msg_send![&*pop, setSourceRect: rect] };
                let _: () = unsafe { msg_send![&*pop, setPermittedArrowDirections: 0usize] };
            }
        }

        let nil_completion: *const AnyObject = std::ptr::null();
        let _: () = unsafe {
            msg_send![
                &*top_vc,
                presentViewController: &*avc,
                animated: Bool::YES,
                completion: nil_completion
            ]
        };
        Ok(NativeShareResult::Presented)
    }

    pub(super) fn present_document_export_picker_with_retry<F>(
        path: PathBuf,
        allow_retry: bool,
        on_done: F,
    ) where
        F: FnOnce(NativeShareResult) + Send + 'static,
    {
        let retries_left: u8 = if allow_retry { 3 } else { 0 };
        present_document_export_picker_with_retries(path, retries_left, on_done);
    }

    fn present_document_export_picker_with_retries<F>(path: PathBuf, retries_left: u8, on_done: F)
    where
        F: FnOnce(NativeShareResult) + Send + 'static,
    {
        dispatch2::DispatchQueue::main().exec_async(
            move || match try_present_document_export_picker(&path) {
                Ok(res) => on_done(res),
                Err(()) if retries_left > 0 => {
                    let when = dispatch2::DispatchTime::NOW.time(220_000_000);
                    let _ = dispatch2::DispatchQueue::main().after(when, move || {
                        present_document_export_picker_with_retries(
                            path,
                            retries_left - 1,
                            on_done,
                        );
                    });
                }
                Err(()) => on_done(NativeShareResult::Busy),
            },
        );
    }

    fn try_present_document_export_picker(path: &Path) -> Result<NativeShareResult, ()> {
        if !path.exists() {
            return Ok(NativeShareResult::Failed(
                "export file missing on disk".into(),
            ));
        }
        let top_vc = match unsafe { root_vc_for_presentation() } {
            RootPresentationTarget::Ready(vc) => vc,
            RootPresentationTarget::Busy => return Err(()),
            RootPresentationTarget::Unavailable => return Ok(NativeShareResult::Unavailable),
        };
        let Some(url) = (unsafe { apple_helpers::nsurl_file_url(path) }) else {
            return Ok(NativeShareResult::Failed("invalid file URL".into()));
        };
        let Some(urls) = (unsafe { apple_helpers::nsarray_single(&url) }) else {
            return Ok(NativeShareResult::Failed(
                "failed to construct NSArray".into(),
            ));
        };
        let Some(picker_cls) = AnyClass::get(c"UIDocumentPickerViewController") else {
            return Ok(NativeShareResult::Unavailable);
        };
        let alloc: Allocated<AnyObject> = unsafe { msg_send![picker_cls, alloc] };
        let picker: Option<Retained<AnyObject>> =
            unsafe { msg_send![alloc, initForExportingURLs: &*urls, asCopy: Bool::YES] };
        let Some(picker) = picker else {
            return Ok(NativeShareResult::Failed(
                "UIDocumentPickerViewController initForExportingURLs returned nil".into(),
            ));
        };

        let popover: Option<Retained<AnyObject>> =
            unsafe { msg_send![&*picker, popoverPresentationController] };
        if let Some(pop) = popover {
            let view: Option<Retained<AnyObject>> = unsafe { msg_send![&*top_vc, view] };
            if let Some(view) = view {
                let bounds: CGRect = unsafe { msg_send![&*view, bounds] };
                let rect = CGRect::new(
                    CGPoint::new(bounds.size.width * 0.5, bounds.size.height * 0.5),
                    CGSize::new(1.0, 1.0),
                );
                let _: () = unsafe { msg_send![&*pop, setSourceView: &*view] };
                let _: () = unsafe { msg_send![&*pop, setSourceRect: rect] };
                let _: () = unsafe { msg_send![&*pop, setPermittedArrowDirections: 0usize] };
            }
        }

        let nil_completion: *const AnyObject = std::ptr::null();
        let _: () = unsafe {
            msg_send![
                &*top_vc,
                presentViewController: &*picker,
                animated: Bool::YES,
                completion: nil_completion
            ]
        };
        Ok(NativeShareResult::Presented)
    }

    pub(super) fn save_to_photo_library<F>(path: PathBuf, is_video: bool, on_done: F)
    where
        F: FnOnce(NativeShareResult) + Send + 'static,
    {
        let cb: Arc<Mutex<Option<F>>> = Arc::new(Mutex::new(Some(on_done)));
        let finish = move |res: NativeShareResult| {
            if let Some(f) = cb.lock().ok().and_then(|mut g| g.take()) {
                f(res);
            }
        };

        if let Err(reason) = crate::share::probe_verified_gallery_media_file(&path, is_video) {
            finish(NativeShareResult::Failed(reason));
            return;
        }
        let Some(ph_lib_cls) = AnyClass::get(c"PHPhotoLibrary") else {
            finish(NativeShareResult::Unavailable);
            return;
        };
        if AnyClass::get(c"PHAssetChangeRequest").is_none() {
            finish(NativeShareResult::Unavailable);
            return;
        }

        // PHAccessLevelAddOnly = 1; PHAuthorizationStatusAuthorized = 3, Limited = 4.
        let finish_auth = finish.clone();
        let auth_block = RcBlock::new(move |status: isize| {
            if status != 3 && status != 4 {
                finish_auth(NativeShareResult::PermissionDenied);
                return;
            }
            let Some(ph_lib_cls) = AnyClass::get(c"PHPhotoLibrary") else {
                finish_auth(NativeShareResult::Unavailable);
                return;
            };
            let shared: Option<Retained<AnyObject>> =
                unsafe { msg_send![ph_lib_cls, sharedPhotoLibrary] };
            let Some(shared) = shared else {
                finish_auth(NativeShareResult::Unavailable);
                return;
            };

            let created = Arc::new(AtomicBool::new(false));
            let created_changes = Arc::clone(&created);
            let p_changes = path.clone();
            let changes_block = RcBlock::new(move || {
                let Some(req_cls) = AnyClass::get(c"PHAssetChangeRequest") else {
                    return;
                };
                let Some(url) = (unsafe { apple_helpers::nsurl_file_url(&p_changes) }) else {
                    return;
                };
                let req: Option<Retained<AnyObject>> = if is_video {
                    unsafe { msg_send![req_cls, creationRequestForAssetFromVideoAtFileURL: &*url] }
                } else {
                    unsafe { msg_send![req_cls, creationRequestForAssetFromImageAtFileURL: &*url] }
                };
                if req.is_some() {
                    created_changes.store(true, Ordering::Release);
                }
            });

            let finish_done = finish_auth.clone();
            let created_done = Arc::clone(&created);
            let done_block = RcBlock::new(move |success: Bool, err: *mut AnyObject| {
                if success.as_bool() && created_done.load(Ordering::Acquire) {
                    finish_done(NativeShareResult::SavedToPhotos);
                } else if success.as_bool() {
                    finish_done(NativeShareResult::Failed(
                        "PHAssetChangeRequest returned nil for unsupported media format".into(),
                    ));
                } else {
                    let msg = if err.is_null() {
                        "PHPhotoLibrary save failed".to_string()
                    } else {
                        let desc: Option<Retained<AnyObject>> =
                            unsafe { msg_send![err, localizedDescription] };
                        desc.and_then(|d| {
                            let ptr: *const std::ffi::c_char =
                                unsafe { msg_send![&*d, UTF8String] };
                            (!ptr.is_null()).then(|| {
                                unsafe { std::ffi::CStr::from_ptr(ptr) }
                                    .to_string_lossy()
                                    .into_owned()
                            })
                        })
                        .unwrap_or_else(|| "PHPhotoLibrary save failed".to_string())
                    };
                    finish_done(NativeShareResult::Failed(msg));
                }
            });

            let _: () = unsafe {
                msg_send![
                    &*shared,
                    performChanges: &*changes_block,
                    completionHandler: &*done_block
                ]
            };
        });

        // Apple Photos SDK (`<Photos/PHPhotoLibrary.h>`):
        //   PHAccessLevelAddOnly   = 1 (requires NSPhotoLibraryAddUsageDescription)
        //   PHAccessLevelReadWrite = 2 (requires NSPhotoLibraryUsageDescription)
        const PH_ACCESS_LEVEL_ADD_ONLY: isize = 1;
        let _: () = unsafe {
            msg_send![
                ph_lib_cls,
                requestAuthorizationForAccessLevel: PH_ACCESS_LEVEL_ADD_ONLY,
                handler: &*auth_block
            ]
        };
    }

    pub(super) fn copy_verified_image_bytes_to_clipboard(
        bytes: &[u8],
        uti: &str,
    ) -> NativeShareResult {
        if bytes.is_empty() {
            return NativeShareResult::Failed("empty clipboard image payload".into());
        }
        let Some(pb_cls) = AnyClass::get(c"UIPasteboard") else {
            return NativeShareResult::Unavailable;
        };
        let pb: Option<Retained<AnyObject>> = unsafe { msg_send![pb_cls, generalPasteboard] };
        let Some(pb) = pb else {
            return NativeShareResult::Unavailable;
        };
        let Some(ns_data) = (unsafe { apple_helpers::nsdata_from_bytes(bytes) }) else {
            return NativeShareResult::Failed("failed to allocate NSData".into());
        };
        let Some(ns_uti) = (unsafe { apple_helpers::nsstring_from_str(uti) }) else {
            return NativeShareResult::Failed("failed to allocate UTI NSString".into());
        };
        let _: () = unsafe { msg_send![&*pb, setData: &*ns_data, forPasteboardType: &*ns_uti] };
        NativeShareResult::Presented
    }
}

#[cfg(target_os = "macos")]
mod macos_impl {
    use super::{NativeShareResult, apple_helpers};
    use objc2::{
        msg_send,
        rc::{Allocated, Retained},
        runtime::{AnyClass, AnyObject, Bool},
    };
    use objc2_core_foundation::{CGPoint, CGRect, CGSize};
    use std::cell::RefCell;
    use std::path::Path;

    #[link(name = "AppKit", kind = "framework")]
    unsafe extern "C" {}

    thread_local! {
        // Keep the latest NSSharingServicePicker alive while its AppKit menu is displayed.
        static ACTIVE_PICKER: RefCell<Option<Retained<AnyObject>>> = const { RefCell::new(None) };
    }

    pub(super) fn present_share_picker(path: &Path) -> NativeShareResult {
        if !path.exists() {
            return NativeShareResult::Failed("share file missing on disk".into());
        }
        let Some(url) = (unsafe { apple_helpers::nsurl_file_url(path) }) else {
            return NativeShareResult::Failed("invalid file URL".into());
        };
        let Some(items) = (unsafe { apple_helpers::nsarray_single(&url) }) else {
            return NativeShareResult::Failed("failed to construct NSArray".into());
        };
        let Some(picker_cls) = AnyClass::get(c"NSSharingServicePicker") else {
            return NativeShareResult::Unavailable;
        };
        let Some(app_cls) = AnyClass::get(c"NSApplication") else {
            return NativeShareResult::Unavailable;
        };
        let app: Option<Retained<AnyObject>> = unsafe { msg_send![app_cls, sharedApplication] };
        let Some(app) = app else {
            return NativeShareResult::Unavailable;
        };
        let key_win: Option<Retained<AnyObject>> = unsafe { msg_send![&*app, keyWindow] };
        let win: Option<Retained<AnyObject>> =
            key_win.or_else(|| unsafe { msg_send![&*app, mainWindow] });
        let Some(win) = win else {
            return NativeShareResult::Unavailable;
        };
        let content_view: Option<Retained<AnyObject>> = unsafe { msg_send![&*win, contentView] };
        let Some(content_view) = content_view else {
            return NativeShareResult::Unavailable;
        };

        let bounds: CGRect = unsafe { msg_send![&*content_view, bounds] };
        let mut pt = CGPoint::new(bounds.size.width * 0.5, 76.0);
        if let Some(ev_cls) = AnyClass::get(c"NSEvent") {
            let screen_pt: CGPoint = unsafe { msg_send![ev_cls, mouseLocation] };
            let screen_rect = CGRect::new(screen_pt, CGSize::new(1.0, 1.0));
            let win_rect: CGRect = unsafe { msg_send![&*win, convertRectFromScreen: screen_rect] };
            let nil_view: *const AnyObject = std::ptr::null();
            let view_pt: CGPoint = unsafe {
                msg_send![&*content_view, convertPoint: win_rect.origin, fromView: nil_view]
            };
            if view_pt.x.is_finite()
                && view_pt.y.is_finite()
                && view_pt.x >= 0.0
                && view_pt.x <= bounds.size.width
                && view_pt.y >= 0.0
                && view_pt.y <= bounds.size.height
            {
                pt = view_pt;
            }
        }

        let alloc: Allocated<AnyObject> = unsafe { msg_send![picker_cls, alloc] };
        let picker: Option<Retained<AnyObject>> =
            unsafe { msg_send![alloc, initWithItems: &*items] };
        let Some(picker) = picker else {
            return NativeShareResult::Failed("NSSharingServicePicker init returned nil".into());
        };
        let anchor_rect = CGRect::new(pt, CGSize::new(1.0, 1.0));
        // NSRectEdgeMinY = 1
        let _: () = unsafe {
            msg_send![
                &*picker,
                showRelativeToRect: anchor_rect,
                ofView: &*content_view,
                preferredEdge: 1usize
            ]
        };
        ACTIVE_PICKER.with(|slot| {
            *slot.borrow_mut() = Some(picker);
        });
        NativeShareResult::Presented
    }

    pub(super) fn write_image_bytes_to_pasteboard(
        pb: &AnyObject,
        bytes: &[u8],
        uti: &str,
    ) -> NativeShareResult {
        let Some(ns_data) = (unsafe { apple_helpers::nsdata_from_bytes(bytes) }) else {
            return NativeShareResult::Failed("failed to allocate NSData".into());
        };
        let Some(ns_uti) = (unsafe { apple_helpers::nsstring_from_str(uti) }) else {
            return NativeShareResult::Failed("failed to allocate UTI NSString".into());
        };
        let _: isize = unsafe { msg_send![pb, clearContents] };
        let ok: Bool = unsafe { msg_send![pb, setData: &*ns_data, forType: &*ns_uti] };
        if ok.as_bool() {
            NativeShareResult::Presented
        } else {
            NativeShareResult::Failed("NSPasteboard setData:forType: returned NO".into())
        }
    }

    pub(super) fn copy_verified_image_bytes_to_clipboard(
        bytes: &[u8],
        uti: &str,
    ) -> NativeShareResult {
        if bytes.is_empty() {
            return NativeShareResult::Failed("empty clipboard image payload".into());
        }
        let Some(pb_cls) = AnyClass::get(c"NSPasteboard") else {
            return NativeShareResult::Unavailable;
        };
        let pb: Option<Retained<AnyObject>> = unsafe { msg_send![pb_cls, generalPasteboard] };
        let Some(pb) = pb else {
            return NativeShareResult::Unavailable;
        };
        write_image_bytes_to_pasteboard(&pb, bytes, uti)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn apple_clipboard_uti_maps_standard_raster_mimes() {
        assert_eq!(
            apple_clipboard_uti_for_mime("image/png"),
            Some("public.png")
        );
        assert_eq!(
            apple_clipboard_uti_for_mime("IMAGE/JPEG"),
            Some("public.jpeg")
        );
        assert_eq!(
            apple_clipboard_uti_for_mime("image/jpg"),
            Some("public.jpeg")
        );
        assert_eq!(
            apple_clipboard_uti_for_mime("image/gif"),
            Some("com.compuserve.gif")
        );
        assert_eq!(
            apple_clipboard_uti_for_mime("image/webp"),
            Some("org.webmproject.webp")
        );
        assert_eq!(
            apple_clipboard_uti_for_mime("image/bmp"),
            Some("com.microsoft.bmp")
        );
        assert_eq!(
            apple_clipboard_uti_for_mime("image/tiff"),
            Some("public.tiff")
        );
        assert_eq!(
            apple_clipboard_uti_for_mime("image/heic"),
            Some("public.heic")
        );
        assert_eq!(
            apple_clipboard_uti_for_mime("image/heif"),
            Some("public.heif")
        );
        assert_eq!(apple_clipboard_uti_for_mime("image/svg+xml"), None);
        assert_eq!(apple_clipboard_uti_for_mime("application/pdf"), None);
    }

    #[test]
    fn clipboard_raster_sniffer_verifies_magic_headers_and_rejects_spoofed_payloads() {
        let png = [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
        let jpeg = [0xFF, 0xD8, 0xFF, 0xE0];
        let gif = b"GIF89a\x01\x00";
        let webp = b"RIFF\x24\x00\x00\x00WEBPVP8 ";
        let mut bmp = [0u8; 18];
        bmp[0..2].copy_from_slice(b"BM");
        bmp[14..18].copy_from_slice(&40u32.to_le_bytes());
        let tiff_le = [b'I', b'I', 0x2A, 0x00, 0x08, 0x00, 0x00, 0x00];
        let tiff_be = [b'M', b'M', 0x00, 0x2A, 0x00, 0x00, 0x00, 0x08];
        let heic = b"\x00\x00\x00\x18ftypheic\x00\x00\x00\x00";
        let heif = b"\x00\x00\x00\x18ftypmif1\x00\x00\x00\x00";

        assert_eq!(resolve_verified_apple_clipboard_uti(&png), Ok("public.png"));
        assert_eq!(
            resolve_verified_apple_clipboard_uti(&jpeg),
            Ok("public.jpeg")
        );
        assert_eq!(
            resolve_verified_apple_clipboard_uti(gif),
            Ok("com.compuserve.gif")
        );
        assert_eq!(
            resolve_verified_apple_clipboard_uti(webp),
            Ok("org.webmproject.webp")
        );
        assert_eq!(
            resolve_verified_apple_clipboard_uti(&bmp),
            Ok("com.microsoft.bmp")
        );
        assert_eq!(
            resolve_verified_apple_clipboard_uti(&tiff_le),
            Ok("public.tiff")
        );
        assert_eq!(
            resolve_verified_apple_clipboard_uti(&tiff_be),
            Ok("public.tiff")
        );
        assert_eq!(
            resolve_verified_apple_clipboard_uti(heic),
            Ok("public.heic")
        );
        assert_eq!(
            resolve_verified_apple_clipboard_uti(heif),
            Ok("public.heif")
        );

        // Must reject empty, SVG, HTML, PDF, plain text, and corrupt BMP/HEIC/MP4 headers.
        for bad in [
            &b""[..],
            b"<svg xmlns=\"http://www.w3.org/2000/svg\"><script>alert(1)</script></svg>",
            b"<!DOCTYPE html><html><body>hi</body></html>",
            b"%PDF-1.7\n...",
            b"BMnot-a-valid-dib-header-size",
            b"\x00\x00\x00\x18ftypmp42\x00\x00\x00\x00",
            b"random corrupt bytes",
        ] {
            assert!(
                resolve_verified_apple_clipboard_uti(bad).is_err(),
                "must reject unverified payload: {bad:?}"
            );
        }

        // On Apple targets, copy_image_bytes_to_clipboard must NEVER fall back to a
        // spoofed caller MIME (`image/png`) when magic-byte verification fails.
        #[cfg(any(target_os = "macos", target_os = "ios"))]
        for spoofed in [
            &b"<svg><script>alert(1)</script></svg>"[..],
            b"<html>not an image</html>",
            b"corrupt-bytes",
            b"",
        ] {
            let outcome = std::sync::Arc::new(std::sync::Mutex::new(None));
            let slot = std::sync::Arc::clone(&outcome);
            copy_image_bytes_to_clipboard(spoofed.to_vec(), "image/png".into(), move |res| {
                *slot.lock().unwrap() = Some(res);
            });
            let res = outcome.lock().unwrap().take();
            assert!(
                matches!(res, Some(NativeShareResult::Failed(_))),
                "spoofed payload with image/png hint must fail immediately, got {res:?}"
            );
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_private_pasteboard_writes_raw_png_bytes_losslessly() {
        use objc2::{
            msg_send,
            rc::Retained,
            runtime::{AnyClass, AnyObject},
        };
        // Minimal valid 1x1 PNG header + payload.
        const SAMPLE_PNG: &[u8] = &[
            0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, b'I', b'H',
            b'D', b'R', 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00,
            0x00, 0x1F, 0x15, 0xC4, 0x89, 0x00, 0x00, 0x00, 0x0A, b'I', b'D', b'A', b'T', 0x78,
            0x9C, 0x63, 0x00, 0x01, 0x00, 0x00, 0x05, 0x00, 0x01, 0x0D, 0x0A, 0x2D, 0xB4, 0x00,
            0x00, 0x00, 0x00, b'I', b'E', b'N', b'D', 0xAE, 0x42, 0x60, 0x82,
        ];
        let pb_cls = AnyClass::get(c"NSPasteboard").expect("NSPasteboard class");
        let pb: Option<Retained<AnyObject>> =
            unsafe { msg_send![pb_cls, pasteboardWithUniqueName] };
        let pb = pb.expect("unique private pasteboard");
        let res = macos_impl::write_image_bytes_to_pasteboard(&pb, SAMPLE_PNG, "public.png");
        assert_eq!(res, NativeShareResult::Presented);
        let ns_uti = unsafe { apple_helpers::nsstring_from_str("public.png") }.expect("uti");
        let read_data: Option<Retained<AnyObject>> =
            unsafe { msg_send![&*pb, dataForType: &*ns_uti] };
        let read_data = read_data.expect("pasteboard PNG data");
        let len: usize = unsafe { msg_send![&*read_data, length] };
        let ptr: *const std::ffi::c_void = unsafe { msg_send![&*read_data, bytes] };
        assert_eq!(len, SAMPLE_PNG.len());
        let roundtrip = unsafe { std::slice::from_raw_parts(ptr.cast::<u8>(), len) };
        assert_eq!(roundtrip, SAMPLE_PNG);
        let _: () = unsafe { msg_send![&*pb, releaseGlobally] };
    }

    #[test]
    fn install_android_apk_validates_extension_symlink_and_zip_magic() {
        let dir =
            std::env::temp_dir().join(format!("oarchat-nshm-apk-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        // Missing file -> Failed
        assert!(matches!(
            install_android_apk(&dir.join("missing.apk")),
            AndroidApkInstallOutcome::Failed(_)
        ));
        // Directory with .apk suffix -> Failed
        let fake_dir = dir.join("dir.apk");
        std::fs::create_dir_all(&fake_dir).unwrap();
        assert!(matches!(
            install_android_apk(&fake_dir),
            AndroidApkInstallOutcome::Failed(_)
        ));
        // Wrong extension -> Failed
        let txt = dir.join("payload.zip");
        std::fs::write(&txt, b"PK\x03\x04hello").unwrap();
        assert!(matches!(
            install_android_apk(&txt),
            AndroidApkInstallOutcome::Failed(_)
        ));
        // Bad magic -> Failed
        let html_apk = dir.join("bad.apk");
        std::fs::write(&html_apk, b"<html>not an apk</html>").unwrap();
        assert!(matches!(
            install_android_apk(&html_apk),
            AndroidApkInstallOutcome::Failed(_)
        ));
        // Valid APK file -> passes validation (Unavailable on non-Android host)
        let good_apk = dir.join("OarChat-v1.0.3-android.apk");
        std::fs::write(&good_apk, b"PK\x03\x04fake-apk-body").unwrap();
        assert!(validate_apk_path(&good_apk).is_ok());
        #[cfg(not(target_os = "android"))]
        assert_eq!(
            install_android_apk(&good_apk),
            AndroidApkInstallOutcome::Unavailable
        );
        // Symlink -> Failed
        #[cfg(unix)]
        {
            let link = dir.join("link.apk");
            std::os::unix::fs::symlink(&good_apk, &link).unwrap();
            assert!(matches!(
                install_android_apk(&link),
                AndroidApkInstallOutcome::Failed(_)
            ));
        }

        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(target_os = "android")]
mod android_impl {
    use super::{AndroidApkInstallOutcome, NativeShareResult};
    use jni::{
        JNIEnv,
        objects::{JClass, JObject, JValue},
    };
    use std::mem::ManuallyDrop;
    use std::path::Path;

    enum MediaStoreError {
        PermissionDenied,
        Other(String),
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
            .with_local_frame(64, |env| -> jni::errors::Result<Result<T, String>> {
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

    fn check_jni_exc(env: &mut JNIEnv<'_>, step: &str) -> Result<(), String> {
        if env.exception_check().unwrap_or(false) {
            let _ = env.exception_clear();
            return Err(format!("Android JNI exception during {step}"));
        }
        Ok(())
    }

    fn is_pending_security_exception(env: &mut JNIEnv<'_>) -> bool {
        let Ok(true) = env.exception_check() else {
            return false;
        };
        let Ok(exc) = env.exception_occurred() else {
            let _ = env.exception_clear();
            return false;
        };
        // Clear pending exception BEFORE invoking any JNI checks on `exc` (avoids JNI UB).
        let _ = env.exception_clear();
        if exc.is_null() {
            return false;
        }
        let is_sec = env
            .is_instance_of(&exc, "java/lang/SecurityException")
            .unwrap_or(false);
        if env.exception_check().unwrap_or(false) {
            let _ = env.exception_clear();
        }
        is_sec
    }

    fn map_mediastore_jni_err(
        env: &mut JNIEnv<'_>,
        err: jni::errors::Error,
        step: &str,
    ) -> MediaStoreError {
        if is_pending_security_exception(env) {
            return MediaStoreError::PermissionDenied;
        }
        if env.exception_check().unwrap_or(false) {
            let _ = env.exception_clear();
        }
        MediaStoreError::Other(format!("{step}: {err}"))
    }

    fn check_mediastore_exc(env: &mut JNIEnv<'_>, step: &str) -> Result<(), MediaStoreError> {
        if env.exception_check().unwrap_or(false) {
            if is_pending_security_exception(env) {
                return Err(MediaStoreError::PermissionDenied);
            }
            let _ = env.exception_clear();
            return Err(MediaStoreError::Other(format!(
                "Android JNI exception during {step}"
            )));
        }
        Ok(())
    }

    fn has_write_external_storage_permission(env: &mut JNIEnv<'_>, app_ctx: &JObject<'_>) -> bool {
        let Ok(perm) = env.new_string("android.permission.WRITE_EXTERNAL_STORAGE") else {
            if env.exception_check().unwrap_or(false) {
                let _ = env.exception_clear();
            }
            return false;
        };
        let granted = env
            .call_method(
                app_ctx,
                "checkSelfPermission",
                "(Ljava/lang/String;)I",
                &[JValue::Object(&perm)],
            )
            .and_then(|v| v.i())
            .is_ok_and(|rc| rc == 0);
        if env.exception_check().unwrap_or(false) {
            let _ = env.exception_clear();
            return false;
        }
        granted
    }

    /// Resolves a `content:` URI served by NSH 0.10.1's `com.longbridge.nsh.FilesProvider`
    /// (`<package>.files`). Uses `app_ctx.getClassLoader().loadClass(...)` so class lookup
    /// succeeds reliably on native Rust threads attached to the JVM via `attach_current_thread`.
    fn resolve_fileprovider_uri<'local>(
        env: &mut JNIEnv<'local>,
        app_ctx: &JObject<'local>,
        path: &Path,
    ) -> Result<Option<JObject<'local>>, String> {
        let path_str = path.to_str().ok_or_else(|| "non-utf8 path".to_string())?;
        let jpath = env.new_string(path_str).map_err(|e| e.to_string())?;
        let jfile = env
            .new_object(
                "java/io/File",
                "(Ljava/lang/String;)V",
                &[JValue::Object(&jpath)],
            )
            .map_err(|e| e.to_string())?;
        check_jni_exc(env, "new File")?;

        let loader = env
            .call_method(app_ctx, "getClassLoader", "()Ljava/lang/ClassLoader;", &[])
            .map_err(|e| e.to_string())?
            .l()
            .map_err(|e| e.to_string())?;
        check_jni_exc(env, "Context.getClassLoader")?;
        if loader.is_null() {
            return Ok(None);
        }

        let cls_name = env
            .new_string("com.longbridge.nsh.FilesProvider")
            .map_err(|e| e.to_string())?;
        let cls_obj = match env
            .call_method(
                &loader,
                "loadClass",
                "(Ljava/lang/String;)Ljava/lang/Class;",
                &[JValue::Object(&cls_name)],
            )
            .and_then(|v| v.l())
        {
            Ok(obj) => obj,
            Err(_) => {
                let _ = env.exception_clear();
                return Ok(None);
            }
        };
        if env.exception_check().unwrap_or(false) {
            let _ = env.exception_clear();
            return Ok(None);
        }
        if cls_obj.is_null() {
            return Ok(None);
        }
        let provider_cls = JClass::from(cls_obj);
        let uri_obj = env
            .call_static_method(
                &provider_cls,
                "uriFor",
                "(Landroid/content/Context;Ljava/io/File;)Landroid/net/Uri;",
                &[JValue::Object(app_ctx), JValue::Object(&jfile)],
            )
            .map_err(|e| e.to_string())?
            .l()
            .map_err(|e| e.to_string())?;
        check_jni_exc(env, "FilesProvider.uriFor")?;
        if uri_obj.is_null() {
            return Ok(None);
        }
        Ok(Some(uri_obj))
    }

    fn delete_mediastore_uri(env: &mut JNIEnv<'_>, resolver: &JObject<'_>, item_uri: &JObject<'_>) {
        if env.exception_check().unwrap_or(false) {
            let _ = env.exception_clear();
        }
        let _ = env.call_method(
            resolver,
            "delete",
            "(Landroid/net/Uri;Ljava/lang/String;[Ljava/lang/String;)I",
            &[
                JValue::Object(item_uri),
                JValue::Object(&JObject::null()),
                JValue::Object(&JObject::null()),
            ],
        );
        if env.exception_check().unwrap_or(false) {
            let _ = env.exception_clear();
        }
    }

    fn android_sdk_int(env: &mut JNIEnv<'_>) -> i32 {
        env.get_static_field("android/os/Build$VERSION", "SDK_INT", "I")
            .ok()
            .and_then(|v| v.i().ok())
            .unwrap_or(29)
    }

    /// Streams `file` in 64 KiB chunks into a scoped `MediaStore` collection
    /// (`Images`, `Video`, or `Downloads`), reusing one JNI `byte[]`, verifying
    /// `flush()`, `close()`, and `IS_PENDING = 0` publication (`updated > 0`), and
    /// deleting the orphaned entry if any step fails.
    #[allow(clippy::too_many_arguments)]
    fn stream_into_mediastore(
        env: &mut JNIEnv<'_>,
        app_ctx: &JObject<'_>,
        file: &mut std::fs::File,
        collection_cls: &str,
        display_name: &str,
        eff_mime: &str,
        relative_path: &str,
        use_pending: bool,
    ) -> Result<(), MediaStoreError> {
        use std::io::Read as _;
        let resolver = env
            .call_method(
                app_ctx,
                "getContentResolver",
                "()Landroid/content/ContentResolver;",
                &[],
            )
            .and_then(|v| v.l())
            .map_err(|e| map_mediastore_jni_err(env, e, "getContentResolver"))?;
        let cv = env
            .new_object("android/content/ContentValues", "()V", &[])
            .map_err(|e| map_mediastore_jni_err(env, e, "new ContentValues"))?;
        let put_str = |env: &mut JNIEnv<'_>, k: &str, v: &str| -> Result<(), MediaStoreError> {
            let jk = env
                .new_string(k)
                .map_err(|e| map_mediastore_jni_err(env, e, "new_string"))?;
            let jv = env
                .new_string(v)
                .map_err(|e| map_mediastore_jni_err(env, e, "new_string"))?;
            env.call_method(
                &cv,
                "put",
                "(Ljava/lang/String;Ljava/lang/String;)V",
                &[JValue::Object(&jk), JValue::Object(&jv)],
            )
            .map_err(|e| map_mediastore_jni_err(env, e, "ContentValues.put"))?;
            check_mediastore_exc(env, "ContentValues.put")
        };
        put_str(env, "_display_name", display_name)?;
        put_str(env, "mime_type", eff_mime)?;
        let k_pending = env
            .new_string("is_pending")
            .map_err(|e| map_mediastore_jni_err(env, e, "new_string(is_pending)"))?;
        if use_pending {
            put_str(env, "relative_path", relative_path)?;
            let v_one = env
                .call_static_method(
                    "java/lang/Integer",
                    "valueOf",
                    "(I)Ljava/lang/Integer;",
                    &[JValue::Int(1)],
                )
                .and_then(|v| v.l())
                .map_err(|e| map_mediastore_jni_err(env, e, "Integer.valueOf(1)"))?;
            env.call_method(
                &cv,
                "put",
                "(Ljava/lang/String;Ljava/lang/Integer;)V",
                &[JValue::Object(&k_pending), JValue::Object(&v_one)],
            )
            .map_err(|e| map_mediastore_jni_err(env, e, "ContentValues.put(is_pending=1)"))?;
            check_mediastore_exc(env, "ContentValues.put(is_pending=1)")?;
        }

        let collection_uri = env
            .get_static_field(collection_cls, "EXTERNAL_CONTENT_URI", "Landroid/net/Uri;")
            .and_then(|v| v.l())
            .map_err(|e| map_mediastore_jni_err(env, e, "EXTERNAL_CONTENT_URI"))?;

        let item_uri = env
            .call_method(
                &resolver,
                "insert",
                "(Landroid/net/Uri;Landroid/content/ContentValues;)Landroid/net/Uri;",
                &[JValue::Object(&collection_uri), JValue::Object(&cv)],
            )
            .and_then(|v| v.l())
            .map_err(|e| map_mediastore_jni_err(env, e, "MediaStore.insert"))?;
        check_mediastore_exc(env, "MediaStore.insert")?;
        if item_uri.is_null() {
            return Err(MediaStoreError::Other(
                "MediaStore insert returned null".into(),
            ));
        }

        let write_and_publish = (|| -> Result<(), MediaStoreError> {
            let out_stream = env
                .call_method(
                    &resolver,
                    "openOutputStream",
                    "(Landroid/net/Uri;)Ljava/io/OutputStream;",
                    &[JValue::Object(&item_uri)],
                )
                .and_then(|v| v.l())
                .map_err(|e| map_mediastore_jni_err(env, e, "openOutputStream"))?;
            check_mediastore_exc(env, "openOutputStream")?;
            if out_stream.is_null() {
                return Err(MediaStoreError::Other(
                    "openOutputStream returned null".into(),
                ));
            }

            const CHUNK_LEN: usize = 64 * 1024;
            let mut buf = vec![0u8; CHUNK_LEN];
            let mut i8_buf = vec![0i8; CHUNK_LEN];
            let jchunk = env
                .new_byte_array(CHUNK_LEN as i32)
                .map_err(|e| map_mediastore_jni_err(env, e, "new_byte_array"))?;
            let mut stream_res: Result<(), MediaStoreError> = Ok(());
            loop {
                match file.read(&mut buf) {
                    Ok(0) => break,
                    Ok(n) => {
                        for (dst, &src) in i8_buf[..n].iter_mut().zip(&buf[..n]) {
                            *dst = src as i8;
                        }
                        if let Err(e) = env.set_byte_array_region(&jchunk, 0, &i8_buf[..n]) {
                            stream_res =
                                Err(map_mediastore_jni_err(env, e, "set_byte_array_region"));
                            break;
                        }
                        if let Err(e) = env.call_method(
                            &out_stream,
                            "write",
                            "([BII)V",
                            &[
                                JValue::Object(jchunk.as_ref()),
                                JValue::Int(0),
                                JValue::Int(n as i32),
                            ],
                        ) {
                            stream_res = Err(map_mediastore_jni_err(env, e, "OutputStream.write"));
                            break;
                        }
                        if let Err(e) = check_mediastore_exc(env, "OutputStream.write") {
                            stream_res = Err(e);
                            break;
                        }
                    }
                    Err(e) => {
                        stream_res = Err(MediaStoreError::Other(format!("read chunk failed: {e}")));
                        break;
                    }
                }
            }
            if stream_res.is_ok() {
                if let Err(e) = env.call_method(&out_stream, "flush", "()V", &[]) {
                    stream_res = Err(map_mediastore_jni_err(env, e, "OutputStream.flush"));
                } else if let Err(e) = check_mediastore_exc(env, "OutputStream.flush") {
                    stream_res = Err(e);
                }
            }
            // Clear any pending Java exception BEFORE calling `OutputStream.close()` so JNI
            // never invokes a method with an uncleared exception (JNI UB).
            if env.exception_check().unwrap_or(false) {
                let _ = env.exception_clear();
            }
            let close_res = env
                .call_method(&out_stream, "close", "()V", &[])
                .map_err(|e| map_mediastore_jni_err(env, e, "OutputStream.close"))
                .and_then(|_| check_mediastore_exc(env, "OutputStream.close"));
            if env.exception_check().unwrap_or(false) {
                let _ = env.exception_clear();
            }
            stream_res?;
            close_res?;

            if use_pending {
                let cv_done = env
                    .new_object("android/content/ContentValues", "()V", &[])
                    .map_err(|e| map_mediastore_jni_err(env, e, "new ContentValues"))?;
                let v_zero = env
                    .call_static_method(
                        "java/lang/Integer",
                        "valueOf",
                        "(I)Ljava/lang/Integer;",
                        &[JValue::Int(0)],
                    )
                    .and_then(|v| v.l())
                    .map_err(|e| map_mediastore_jni_err(env, e, "Integer.valueOf(0)"))?;
                env.call_method(
                    &cv_done,
                    "put",
                    "(Ljava/lang/String;Ljava/lang/Integer;)V",
                    &[JValue::Object(&k_pending), JValue::Object(&v_zero)],
                )
                .map_err(|e| map_mediastore_jni_err(env, e, "ContentValues.put(is_pending=0)"))?;
                check_mediastore_exc(env, "ContentValues.put(is_pending=0)")?;

                let updated = env
                    .call_method(
                        &resolver,
                        "update",
                        "(Landroid/net/Uri;Landroid/content/ContentValues;Ljava/lang/String;[Ljava/lang/String;)I",
                        &[
                            JValue::Object(&item_uri),
                            JValue::Object(&cv_done),
                            JValue::Object(&JObject::null()),
                            JValue::Object(&JObject::null()),
                        ],
                    )
                    .and_then(|v| v.i())
                    .map_err(|e| map_mediastore_jni_err(env, e, "MediaStore.update(is_pending=0)"))?;
                check_mediastore_exc(env, "MediaStore.update(is_pending=0)")?;
                if updated <= 0 {
                    return Err(MediaStoreError::Other(
                        "MediaStore publish (is_pending=0) updated 0 rows".into(),
                    ));
                }
            }
            Ok(())
        })();

        if let Err(err) = write_and_publish {
            delete_mediastore_uri(env, &resolver, &item_uri);
            return Err(err);
        }
        Ok(())
    }

    pub(super) fn save_to_media_store(
        path: &Path,
        _mime: &str,
        is_video: bool,
    ) -> NativeShareResult {
        let verified = match crate::share::probe_verified_gallery_media_file(path, is_video) {
            Ok(v) => v,
            Err(msg) => return NativeShareResult::Failed(msg),
        };
        let mut file = match std::fs::File::open(path) {
            Ok(f) => f,
            Err(_) => return NativeShareResult::Failed("failed to open local media file".into()),
        };
        let display_name = crate::share::build_verified_gallery_display_name(path, verified);
        let eff_mime = verified.mime;
        let collection_cls = if verified.is_video {
            "android/provider/MediaStore$Video$Media"
        } else {
            "android/provider/MediaStore$Images$Media"
        };
        let rel_path = if verified.is_video {
            "Movies/OarChat"
        } else {
            "Pictures/OarChat"
        };

        enum MediaSaveOutcome {
            Saved,
            PermissionDenied,
            DegradeToCallerShare,
        }

        let res = with_android_ctx(|env, app_ctx| {
            let sdk = android_sdk_int(env);
            // Android 8–9 (API 26–28) requires legacy `WRITE_EXTERNAL_STORAGE` to insert into
            // MediaStore. When ungranted, return `Unavailable` so the caller degrades cleanly
            // to a single `share_local_file` chooser instead of throwing SecurityException or
            // presenting a duplicate share sheet.
            if sdk < 29 && !has_write_external_storage_permission(env, app_ctx) {
                return Ok(MediaSaveOutcome::DegradeToCallerShare);
            }
            match stream_into_mediastore(
                env,
                app_ctx,
                &mut file,
                collection_cls,
                &display_name,
                eff_mime,
                rel_path,
                sdk >= 29,
            ) {
                Ok(()) => Ok(MediaSaveOutcome::Saved),
                Err(MediaStoreError::PermissionDenied) => Ok(MediaSaveOutcome::PermissionDenied),
                Err(MediaStoreError::Other(msg)) => Err(msg),
            }
        });

        match res {
            Ok(MediaSaveOutcome::Saved) => NativeShareResult::SavedToPhotos,
            Ok(MediaSaveOutcome::PermissionDenied) => NativeShareResult::PermissionDenied,
            Ok(MediaSaveOutcome::DegradeToCallerShare) => NativeShareResult::Unavailable,
            Err(e) => NativeShareResult::Failed(e),
        }
    }

    pub(super) fn save_to_public_downloads(
        path: &Path,
        display_name: &str,
        mime: &str,
    ) -> NativeShareResult {
        // S6-5: Reject symlinks/non-regular files and strip Bidi overrides, control
        // chars, and path separators from `display_name` before MediaStore insertion.
        let Ok(meta) = std::fs::symlink_metadata(path) else {
            return NativeShareResult::Failed("failed to stat local download file".into());
        };
        if meta.file_type().is_symlink() || !meta.is_file() {
            return NativeShareResult::Failed("refusing to export non-regular file".into());
        }
        let mut file = match std::fs::File::open(path) {
            Ok(f) => f,
            Err(_) => {
                return NativeShareResult::Failed("failed to open local download file".into());
            }
        };
        let raw_name = if display_name.trim().is_empty() {
            path.file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("oarchat-file")
        } else {
            display_name
        };
        let sanitized = crate::share::sanitize_public_download_display_name(raw_name);
        let eff_name = if sanitized.is_empty() {
            "oarchat-file"
        } else {
            sanitized.as_str()
        };
        let eff_mime = if mime.trim().is_empty() {
            "application/octet-stream"
        } else {
            mime
        };

        enum DownloadOutcome {
            Saved,
            PermissionDenied,
            FallbackShare,
        }
        let res = with_android_ctx(|env, app_ctx| {
            if android_sdk_int(env) < 29 {
                return Ok(DownloadOutcome::FallbackShare);
            }
            match stream_into_mediastore(
                env,
                app_ctx,
                &mut file,
                "android/provider/MediaStore$Downloads",
                eff_name,
                eff_mime,
                "Download/OarChat",
                true,
            ) {
                Ok(()) => Ok(DownloadOutcome::Saved),
                Err(MediaStoreError::PermissionDenied) => Ok(DownloadOutcome::PermissionDenied),
                Err(MediaStoreError::Other(msg)) => Err(msg),
            }
        });

        match res {
            Ok(DownloadOutcome::Saved) => NativeShareResult::SavedToDownloads,
            Ok(DownloadOutcome::PermissionDenied) => NativeShareResult::PermissionDenied,
            Ok(DownloadOutcome::FallbackShare) => share_file(path, eff_mime),
            Err(e) => NativeShareResult::Failed(e),
        }
    }

    pub(super) fn copy_image_to_clipboard(path: &Path) -> NativeShareResult {
        if !path.exists() {
            return NativeShareResult::Failed("clipboard image file missing".into());
        }
        let res = with_android_ctx(|env, app_ctx| {
            let Some(uri) = resolve_fileprovider_uri(env, app_ctx, path)? else {
                return Err("UNAVAILABLE".into());
            };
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
            let jlabel = env.new_string("OarChat Image").map_err(|e| e.to_string())?;
            let clip = env
                .call_static_method(
                    "android/content/ClipData",
                    "newUri",
                    "(Landroid/content/ContentResolver;Ljava/lang/CharSequence;Landroid/net/Uri;)Landroid/content/ClipData;",
                    &[
                        JValue::Object(&resolver),
                        JValue::Object(&jlabel),
                        JValue::Object(&uri),
                    ],
                )
                .map_err(|e| e.to_string())?
                .l()
                .map_err(|e| e.to_string())?;
            check_jni_exc(env, "ClipData.newUri")?;
            if clip.is_null() {
                return Err("ClipData.newUri returned null".into());
            }
            let svc_name = env.new_string("clipboard").map_err(|e| e.to_string())?;
            let cm = env
                .call_method(
                    app_ctx,
                    "getSystemService",
                    "(Ljava/lang/String;)Ljava/lang/Object;",
                    &[JValue::Object(&svc_name)],
                )
                .map_err(|e| e.to_string())?
                .l()
                .map_err(|e| e.to_string())?;
            check_jni_exc(env, "getSystemService(clipboard)")?;
            if cm.is_null() {
                return Err("UNAVAILABLE".into());
            }
            env.call_method(
                &cm,
                "setPrimaryClip",
                "(Landroid/content/ClipData;)V",
                &[JValue::Object(&clip)],
            )
            .map_err(|e| e.to_string())?;
            check_jni_exc(env, "ClipboardManager.setPrimaryClip")?;
            Ok(())
        });
        match res {
            Ok(()) => NativeShareResult::Presented,
            Err(e) if e == "UNAVAILABLE" => NativeShareResult::Unavailable,
            Err(e) => NativeShareResult::Failed(e),
        }
    }

    pub(super) fn share_file(path: &Path, mime: &str) -> NativeShareResult {
        if !path.exists() {
            return NativeShareResult::Failed("share file missing".into());
        }
        let eff_mime = if mime.trim().is_empty() { "*/*" } else { mime };

        let res = with_android_ctx(|env, app_ctx| {
            let Some(uri) = resolve_fileprovider_uri(env, app_ctx, path)? else {
                return Err("UNAVAILABLE".into());
            };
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

            let action_send = env
                .new_string("android.intent.action.SEND")
                .map_err(|e| e.to_string())?;
            let intent = env
                .new_object(
                    "android/content/Intent",
                    "(Ljava/lang/String;)V",
                    &[JValue::Object(&action_send)],
                )
                .map_err(|e| e.to_string())?;
            let jmime = env.new_string(eff_mime).map_err(|e| e.to_string())?;
            env.call_method(
                &intent,
                "setType",
                "(Ljava/lang/String;)Landroid/content/Intent;",
                &[JValue::Object(&jmime)],
            )
            .map_err(|e| e.to_string())?;
            let extra_stream = env
                .new_string("android.intent.extra.STREAM")
                .map_err(|e| e.to_string())?;
            env.call_method(
                &intent,
                "putExtra",
                "(Ljava/lang/String;Landroid/os/Parcelable;)Landroid/content/Intent;",
                &[JValue::Object(&extra_stream), JValue::Object(&uri)],
            )
            .map_err(|e| e.to_string())?;
            let jlabel = env.new_string("").map_err(|e| e.to_string())?;
            if let Ok(clip_val) = env.call_static_method(
                "android/content/ClipData",
                "newUri",
                "(Landroid/content/ContentResolver;Ljava/lang/CharSequence;Landroid/net/Uri;)Landroid/content/ClipData;",
                &[
                    JValue::Object(&resolver),
                    JValue::Object(&jlabel),
                    JValue::Object(&uri),
                ],
            ) && let Ok(clip_obj) = clip_val.l()
                && !clip_obj.is_null()
            {
                let _ = env.call_method(
                    &intent,
                    "setClipData",
                    "(Landroid/content/ClipData;)V",
                    &[JValue::Object(&clip_obj)],
                );
            }
            if env.exception_check().unwrap_or(false) {
                let _ = env.exception_clear();
            }
            // FLAG_GRANT_READ_URI_PERMISSION = 1
            env.call_method(
                &intent,
                "addFlags",
                "(I)Landroid/content/Intent;",
                &[JValue::Int(1)],
            )
            .map_err(|e| e.to_string())?;

            let chooser = env
                .call_static_method(
                    "android/content/Intent",
                    "createChooser",
                    "(Landroid/content/Intent;Ljava/lang/CharSequence;)Landroid/content/Intent;",
                    &[JValue::Object(&intent), JValue::Object(&JObject::null())],
                )
                .map_err(|e| e.to_string())?
                .l()
                .map_err(|e| e.to_string())?;
            // FLAG_ACTIVITY_NEW_TASK (0x10000000) | FLAG_GRANT_READ_URI_PERMISSION (1)
            env.call_method(
                &chooser,
                "addFlags",
                "(I)Landroid/content/Intent;",
                &[JValue::Int(0x1000_0001)],
            )
            .map_err(|e| e.to_string())?;
            env.call_method(
                app_ctx,
                "startActivity",
                "(Landroid/content/Intent;)V",
                &[JValue::Object(&chooser)],
            )
            .map_err(|e| e.to_string())?;
            check_jni_exc(env, "Context.startActivity(ACTION_SEND)")?;
            Ok(())
        });

        match res {
            Ok(()) => NativeShareResult::Presented,
            Err(e) if e == "UNAVAILABLE" => NativeShareResult::Unavailable,
            Err(e) => NativeShareResult::Failed(e),
        }
    }

    fn describe_jni_err(env: &mut JNIEnv<'_>, err: jni::errors::Error, step: &str) -> String {
        if env.exception_check().unwrap_or(false) {
            let exc_res = env.exception_occurred();
            let _ = env.exception_clear();
            if let Ok(exc) = exc_res
                && !exc.is_null()
            {
                let cls_name = env
                    .call_method(&exc, "getClass", "()Ljava/lang/Class;", &[])
                    .and_then(|v| v.l())
                    .and_then(|cls| {
                        env.call_method(&cls, "getName", "()Ljava/lang/String;", &[])
                            .and_then(|v| v.l())
                    })
                    .and_then(|s| env.get_string((&s).into()).map(String::from))
                    .unwrap_or_else(|_| "JavaException".to_string());
                if env.exception_check().unwrap_or(false) {
                    let _ = env.exception_clear();
                }
                let msg = env
                    .call_method(&exc, "getMessage", "()Ljava/lang/String;", &[])
                    .and_then(|v| v.l())
                    .ok()
                    .filter(|s| !s.is_null())
                    .and_then(|s| env.get_string((&s).into()).ok().map(String::from));
                if env.exception_check().unwrap_or(false) {
                    let _ = env.exception_clear();
                }
                return match msg {
                    Some(m) if !m.trim().is_empty() => format!("{step}: {cls_name}: {m}"),
                    _ => format!("{step}: {cls_name}"),
                };
            }
        }
        format!("{step}: {err}")
    }

    pub(super) fn install_apk(path: &Path) -> AndroidApkInstallOutcome {
        let res = with_android_ctx(|env, app_ctx| {
            // Prefer the foreground Activity so Android 10+ Background Activity Launch (BAL)
            // restrictions never silently drop `startActivity` when an auto-download finishes
            // while the app is backgrounded.
            let Some(activity_ref) = nsh::presenting_activity(env)
                .map_err(|e| describe_jni_err(env, e, "presenting_activity"))?
            else {
                return Ok(AndroidApkInstallOutcome::DeferredInBackground);
            };
            let activity = activity_ref.as_obj();

            // Android 8.0+ (API 26+): verify "Install unknown apps" grant before launching installer.
            if android_sdk_int(env) >= 26 {
                let pm = env
                    .call_method(
                        app_ctx,
                        "getPackageManager",
                        "()Landroid/content/pm/PackageManager;",
                        &[],
                    )
                    .and_then(|v| v.l())
                    .map_err(|e| describe_jni_err(env, e, "getPackageManager"))?;
                if !pm.is_null() {
                    let can_install = env
                        .call_method(&pm, "canRequestPackageInstalls", "()Z", &[])
                        .and_then(|v| v.z())
                        .unwrap_or(true);
                    if env.exception_check().unwrap_or(false) {
                        let _ = env.exception_clear();
                    }
                    if !can_install {
                        let pkg_obj = env
                            .call_method(app_ctx, "getPackageName", "()Ljava/lang/String;", &[])
                            .and_then(|v| v.l())
                            .map_err(|e| describe_jni_err(env, e, "getPackageName"))?;
                        let pkg: String = env
                            .get_string((&pkg_obj).into())
                            .map_err(|e| describe_jni_err(env, e, "getPackageName string"))?
                            .into();
                        let pkg_uri_str = env
                            .new_string(format!("package:{pkg}"))
                            .map_err(|e| describe_jni_err(env, e, "new package uri string"))?;
                        let pkg_uri = env
                            .call_static_method(
                                "android/net/Uri",
                                "parse",
                                "(Ljava/lang/String;)Landroid/net/Uri;",
                                &[JValue::Object(&pkg_uri_str)],
                            )
                            .and_then(|v| v.l())
                            .map_err(|e| describe_jni_err(env, e, "Uri.parse(package:)"))?;
                        let action_manage = env
                            .new_string("android.settings.MANAGE_UNKNOWN_APP_SOURCES")
                            .map_err(|e| {
                                describe_jni_err(env, e, "new MANAGE_UNKNOWN_APP_SOURCES")
                            })?;
                        let settings_intent = env
                            .new_object(
                                "android/content/Intent",
                                "(Ljava/lang/String;Landroid/net/Uri;)V",
                                &[JValue::Object(&action_manage), JValue::Object(&pkg_uri)],
                            )
                            .map_err(|e| {
                                describe_jni_err(env, e, "new Intent(MANAGE_UNKNOWN_APP_SOURCES)")
                            })?;
                        let first_try = env.call_method(
                            activity,
                            "startActivity",
                            "(Landroid/content/Intent;)V",
                            &[JValue::Object(&settings_intent)],
                        );
                        if let Err(first_err) = first_try {
                            let _first_detail = describe_jni_err(
                                env,
                                first_err,
                                "startActivity(MANAGE_UNKNOWN_APP_SOURCES with package URI)",
                            );
                            // Fallback to URI-less settings Intent on OEM ROMs that reject package: URI.
                            let fallback_intent = env
                                .new_object(
                                    "android/content/Intent",
                                    "(Ljava/lang/String;)V",
                                    &[JValue::Object(&action_manage)],
                                )
                                .map_err(|e| {
                                    describe_jni_err(
                                        env,
                                        e,
                                        "new fallback Intent(MANAGE_UNKNOWN_APP_SOURCES)",
                                    )
                                })?;
                            env.call_method(
                                activity,
                                "startActivity",
                                "(Landroid/content/Intent;)V",
                                &[JValue::Object(&fallback_intent)],
                            )
                            .map_err(|e| {
                                describe_jni_err(
                                    env,
                                    e,
                                    "startActivity(MANAGE_UNKNOWN_APP_SOURCES fallback)",
                                )
                            })?;
                        }
                        return Ok(AndroidApkInstallOutcome::NeedsUnknownSourcesPermission);
                    }
                }
            }

            let Some(uri) = resolve_fileprovider_uri(env, app_ctx, path)? else {
                return Ok(AndroidApkInstallOutcome::Unavailable);
            };
            let action_view = env
                .new_string("android.intent.action.VIEW")
                .map_err(|e| describe_jni_err(env, e, "new ACTION_VIEW"))?;
            let intent = env
                .new_object(
                    "android/content/Intent",
                    "(Ljava/lang/String;)V",
                    &[JValue::Object(&action_view)],
                )
                .map_err(|e| describe_jni_err(env, e, "new Intent(ACTION_VIEW)"))?;
            let apk_mime = env
                .new_string("application/vnd.android.package-archive")
                .map_err(|e| describe_jni_err(env, e, "new apk mime"))?;
            env.call_method(
                &intent,
                "setDataAndType",
                "(Landroid/net/Uri;Ljava/lang/String;)Landroid/content/Intent;",
                &[JValue::Object(&uri), JValue::Object(&apk_mime)],
            )
            .map_err(|e| describe_jni_err(env, e, "Intent.setDataAndType"))?;
            // FLAG_GRANT_READ_URI_PERMISSION (1)
            env.call_method(
                &intent,
                "addFlags",
                "(I)Landroid/content/Intent;",
                &[JValue::Int(1)],
            )
            .map_err(|e| describe_jni_err(env, e, "Intent.addFlags"))?;
            env.call_method(
                activity,
                "startActivity",
                "(Landroid/content/Intent;)V",
                &[JValue::Object(&intent)],
            )
            .map_err(|e| describe_jni_err(env, e, "Activity.startActivity(ACTION_VIEW APK)"))?;
            Ok(AndroidApkInstallOutcome::Launched)
        });
        match res {
            Ok(outcome) => outcome,
            Err(err) => AndroidApkInstallOutcome::Failed(err),
        }
    }
}

#[cfg(test)]
mod gallery_media_validation_tests {
    use super::*;

    #[test]
    fn probe_verified_gallery_media_accepts_real_images_and_videos_and_rejects_spoofs() {
        let dir =
            std::env::temp_dir().join(format!("oarchat_nshm_gallery_test_{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);

        let png_path = dir.join("photo.jpg");
        std::fs::write(&png_path, b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR").unwrap();
        let v_png = probe_verified_gallery_media_file(&png_path, false).expect("valid png");
        assert_eq!(v_png.mime, "image/png");
        assert!(!v_png.is_video);
        assert_eq!(
            build_verified_gallery_display_name(&png_path, v_png),
            "photo.png"
        );
        // Mismatched kind (image requested as video) must be rejected.
        assert!(probe_verified_gallery_media_file(&png_path, true).is_err());

        let mp4_path = dir.join("clip.mp4");
        std::fs::write(&mp4_path, b"\x00\x00\x00\x18ftypisom\x00\x00\x02\x00").unwrap();
        let v_mp4 = probe_verified_gallery_media_file(&mp4_path, true).expect("valid mp4");
        assert_eq!(v_mp4.mime, "video/mp4");
        assert!(v_mp4.is_video);
        // Video requested as image must be rejected.
        assert!(probe_verified_gallery_media_file(&mp4_path, false).is_err());

        let webm_path = dir.join("clip.webm");
        std::fs::write(&webm_path, b"\x1A\x45\xDF\xA3\x9F\x42\x82\x84webm\x42\x87").unwrap();
        let v_webm = probe_verified_gallery_media_file(&webm_path, true).expect("valid webm");
        assert_eq!(v_webm.mime, "video/webm");

        // Spoofed SVG, HTML, PDF, and arbitrary bytes with `.png`/`.mp4` extensions must be rejected.
        for (name, payload) in [
            (
                "spoof.png",
                b"<svg xmlns=\"http://www.w3.org/2000/svg\"/>" as &[u8],
            ),
            ("spoof.jpg", b"<!DOCTYPE html><script>alert(1)</script>"),
            ("spoof.mp4", b"%PDF-1.7\n1 0 obj"),
            ("spoof.webp", b"plain text pretending to be media"),
        ] {
            let p = dir.join(name);
            std::fs::write(&p, payload).unwrap();
            assert!(
                probe_verified_gallery_media_file(&p, false).is_err(),
                "must reject spoofed image {name}"
            );
            assert!(
                probe_verified_gallery_media_file(&p, true).is_err(),
                "must reject spoofed video {name}"
            );
        }

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn s6_5_sanitize_public_download_display_name_strips_bidi_and_traversal() {
        let spoof = sanitize_public_download_display_name("invoice\u{202E}gpj.exe");
        assert!(!spoof.contains('\u{202E}'));
        assert_eq!(spoof, "invoicegpj.exe");

        let trav = sanitize_public_download_display_name("../../etc/passwd\0.txt");
        assert!(!trav.contains('/'));
        assert!(!trav.contains('\\'));
        assert!(!trav.contains('\0'));

        assert_eq!(sanitize_public_download_display_name(".."), "");
        assert_eq!(sanitize_public_download_display_name("   "), "");
    }

    #[test]
    fn ios_presentation_readiness_blocks_overlapping_sheets_and_transitions() {
        let ready = IosPresentationSnapshot {
            has_window: true,
            has_presented: false,
            root_being_presented: false,
            root_being_dismissed: false,
            root_has_transition_coordinator: false,
            nav_has_transition_coordinator: false,
        };
        assert_eq!(
            evaluate_ios_presentation_readiness(ready),
            IosPresentationReadiness::Ready
        );
        // Any detached window, existing presented sheet, in-flight modal transition, or
        // active UINavigationController swipe/pop transition must reject concurrent presentation.
        for busy_case in [
            IosPresentationSnapshot {
                has_window: false,
                ..ready
            },
            IosPresentationSnapshot {
                has_presented: true,
                ..ready
            },
            IosPresentationSnapshot {
                root_being_presented: true,
                ..ready
            },
            IosPresentationSnapshot {
                root_being_dismissed: true,
                ..ready
            },
            IosPresentationSnapshot {
                root_has_transition_coordinator: true,
                ..ready
            },
            IosPresentationSnapshot {
                nav_has_transition_coordinator: true,
                ..ready
            },
        ] {
            assert_eq!(
                evaluate_ios_presentation_readiness(busy_case),
                IosPresentationReadiness::Busy
            );
        }
    }

    #[test]
    fn ios_orphan_recovery_preserves_live_sheets_and_heals_frozen_orphans() {
        let healthy = IosOrphanCheckSnapshot {
            app_active: true,
            has_presented: false,
            root_transitioning: false,
            root_being_presented: false,
            root_being_dismissed: false,
            root_view_transformed: false,
            root_view_dimmed: false,
            root_view_interactive: true,
            presented_being_presented: false,
            presented_being_dismissed: false,
            presented_transitioning: false,
            presented_view_visible: false,
        };
        assert_eq!(
            evaluate_ios_orphan_recovery(healthy),
            IosOrphanRecovery::None
        );

        // Live visible sheet (e.g., user switched apps with PHPicker open and came back): never touch!
        let live_sheet = IosOrphanCheckSnapshot {
            has_presented: true,
            root_view_transformed: true,
            presented_view_visible: true,
            ..healthy
        };
        assert_eq!(
            evaluate_ios_orphan_recovery(live_sheet),
            IosOrphanRecovery::None
        );

        // Transitioning sheet (still animating in or out): never interrupt!
        for mid_transition in [
            IosOrphanCheckSnapshot {
                has_presented: true,
                presented_being_presented: true,
                ..healthy
            },
            IosOrphanCheckSnapshot {
                has_presented: true,
                presented_being_dismissed: true,
                ..healthy
            },
            IosOrphanCheckSnapshot {
                has_presented: true,
                presented_transitioning: true,
                ..healthy
            },
            IosOrphanCheckSnapshot {
                has_presented: true,
                root_transitioning: true,
                ..healthy
            },
            IosOrphanCheckSnapshot {
                app_active: false,
                has_presented: true,
                ..healthy
            },
        ] {
            assert_eq!(
                evaluate_ios_orphan_recovery(mid_transition),
                IosOrphanRecovery::None
            );
        }

        // Zombie invisible presentedViewController (sheet vanished / extension crashed while
        // root stays scaled & dimmed): must dismiss to unfreeze app!
        let zombie_sheet = IosOrphanCheckSnapshot {
            has_presented: true,
            root_view_transformed: true,
            presented_view_visible: false,
            ..healthy
        };
        assert_eq!(
            evaluate_ios_orphan_recovery(zombie_sheet),
            IosOrphanRecovery::DismissZombiePresented
        );

        // No presentedViewController at all, yet root view remained scaled/dimmed/non-interactive:
        // must reset root transform/dimming/interaction!
        for stale_root in [
            IosOrphanCheckSnapshot {
                root_view_transformed: true,
                ..healthy
            },
            IosOrphanCheckSnapshot {
                root_view_dimmed: true,
                ..healthy
            },
            IosOrphanCheckSnapshot {
                root_view_interactive: false,
                ..healthy
            },
        ] {
            assert_eq!(
                evaluate_ios_orphan_recovery(stale_root),
                IosOrphanRecovery::ResetRootTransform
            );
        }
    }
}
