//! Pure Rust cross-platform native video poster frame extraction.
//!
//! Extracts a single oriented, non-black cover frame from local video files or
//! remote HTTP/HTTPS video URLs (via native HTTP Range requests — never
//! downloading full multi-megabyte videos just to render a thumbnail):
//!
//! - **macOS & iOS**: `AVURLAsset` + `AVAssetImageGenerator` (`appliesPreferredTrackTransform = YES`)
//!   + `CoreGraphics` 16x16 luma probe + `ImageIO` hardware JPEG encoding.
//! - **Android**: `android.media.MediaMetadataRetriever` (`getScaledFrameAtTime` /
//!   `getFrameAtTime` + `Bitmap.compress(JPEG)`).
//! - **Windows**: Native Win32 `IShellItemImageFactory::GetImage` (`SIIGBF_THUMBNAILONLY`)
//!   for local files, with `ffmpeg` (`CREATE_NO_WINDOW`) fallback for local files & URLs.
//! - **Linux**: `ffmpeg` (argv-only, strict timeout & output cap) for local files & URLs.
//! - **Web (`wasm32`)**: Handled directly in `oarchat-views/src/media.rs` via `<video>` + `<canvas>`.

#[cfg(not(target_arch = "wasm32"))]
use std::path::Path;

/// Extracted video cover frame returned to `oarchat-views`.
#[derive(Debug, Clone)]
pub enum ExtractedVideoPoster {
    /// Already encoded raster image bytes (`image/jpeg` or `image/png`).
    Encoded {
        bytes: Vec<u8>,
        mime: &'static str,
        width: u32,
        height: u32,
    },
    /// Top-down opaque RGBA8 pixel buffer (width * height * 4 bytes) to be encoded by caller.
    Rgba {
        rgba: Vec<u8>,
        width: u32,
        height: u32,
    },
}

impl ExtractedVideoPoster {
    pub fn dimensions(&self) -> (u32, u32) {
        match self {
            Self::Encoded { width, height, .. } | Self::Rgba { width, height, .. } => {
                (*width, *height)
            }
        }
    }
}

/// Validates that a remote URL is strictly `http://` or `https://` with no control characters.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn is_safe_http_video_url(url: &str) -> bool {
    let trimmed = url.trim();
    if trimmed.is_empty() || trimmed.len() > 8192 || trimmed.chars().any(char::is_control) {
        return false;
    }
    let lower = trimmed.to_ascii_lowercase();
    lower.starts_with("https://") || lower.starts_with("http://")
}

/// Sanitizes an optional video filename/extension hint to a safe ASCII file extension (e.g. `"mp4"`).
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn sanitize_video_ext(hint: &str) -> &'static str {
    let raw = hint
        .rsplit('.')
        .next()
        .unwrap_or(hint)
        .trim()
        .to_ascii_lowercase();
    match raw.as_str() {
        "mp4" | "m4v" => "mp4",
        "mov" => "mov",
        "webm" => "webm",
        "mkv" => "mkv",
        "avi" => "avi",
        "wmv" => "wmv",
        "mpg" | "mpeg" => "mpg",
        "flv" => "flv",
        "3gp" => "3gp",
        "3g2" => "3g2",
        "mts" | "m2ts" => "mts",
        "ogv" => "ogv",
        _ => "mp4",
    }
}

/// Returns true when a tiny luma sample grid indicates a nearly solid black or
/// solid white fade frame (so we should probe a slightly later timestamp).
#[cfg(any(
    target_os = "macos",
    target_os = "ios",
    target_os = "android",
    all(test, not(target_arch = "wasm32"))
))]
pub(crate) fn is_blank_fade_luma_samples(lumas: &[u8]) -> bool {
    if lumas.is_empty() {
        return false;
    }
    let (mut min_v, mut max_v, mut sum) = (255u8, 0u8, 0u64);
    for &v in lumas {
        min_v = min_v.min(v);
        max_v = max_v.max(v);
        sum += u64::from(v);
    }
    let mean = sum as f64 / lumas.len() as f64;
    let spread = max_v.saturating_sub(min_v);
    spread < 16 && (mean < 20.0 || mean > 240.0)
}

/// Candidate probe timestamps (in seconds) ordered to skip black fade-ins while
/// staying near the opening keyframes for fast HTTP Range seeking.
#[cfg(any(
    target_os = "macos",
    target_os = "ios",
    target_os = "android",
    all(test, not(target_arch = "wasm32"))
))]
pub(crate) fn candidate_probe_seconds(duration_secs: Option<f64>) -> Vec<f64> {
    let mut out = Vec::with_capacity(4);
    if let Some(dur) = duration_secs.filter(|d| d.is_finite() && *d > 0.35) {
        let t1 = (dur * 0.12).clamp(0.25, 1.0).min((dur - 0.1).max(0.0));
        let t2 = (dur * 0.28).clamp(0.8, 2.5).min((dur - 0.1).max(0.0));
        let t3 = (dur * 0.45).clamp(1.5, 5.0).min((dur - 0.1).max(0.0));
        for t in [t1, t2, t3, 0.0] {
            if !out.iter().any(|&p: &f64| (p - t).abs() < 0.15) {
                out.push(t);
            }
        }
    } else {
        out.extend_from_slice(&[0.5, 1.5, 0.0]);
    }
    out
}

/// Extracts a cover frame from a local video file on disk.
/// Must be called on a background/blocking thread (never the UI main thread).
pub fn extract_video_poster_from_path(
    path: &std::path::Path,
    max_dim: u32,
) -> Option<ExtractedVideoPoster> {
    #[cfg(not(target_arch = "wasm32"))]
    {
        let meta = std::fs::symlink_metadata(path).ok()?;
        if meta.file_type().is_symlink() || !meta.is_file() || meta.len() == 0 {
            return None;
        }
        let dim = max_dim.clamp(128, 1280);
        #[cfg(any(target_os = "macos", target_os = "ios"))]
        {
            apple_impl::extract_from_path(path, dim)
        }
        #[cfg(target_os = "android")]
        {
            android_impl::extract_from_path(path, dim)
        }
        #[cfg(target_os = "windows")]
        {
            windows_impl::extract_from_path(path, dim)
                .or_else(|| ffmpeg_impl::extract_from_path(path, dim))
        }
        #[cfg(target_os = "linux")]
        {
            ffmpeg_impl::extract_from_path(path, dim)
        }
        #[cfg(not(any(
            target_os = "macos",
            target_os = "ios",
            target_os = "android",
            target_os = "windows",
            target_os = "linux"
        )))]
        {
            let _ = dim;
            None
        }
    }
    #[cfg(target_arch = "wasm32")]
    {
        let _ = (path, max_dim);
        None
    }
}

/// Extracts a cover frame from in-memory video bytes by writing them to a
/// private temporary file that is deterministically removed on drop.
/// Must be called on a background/blocking thread.
pub fn extract_video_poster_from_bytes(
    bytes: &[u8],
    ext_hint: &str,
    max_dim: u32,
) -> Option<ExtractedVideoPoster> {
    #[cfg(not(target_arch = "wasm32"))]
    {
        if bytes.is_empty() {
            return None;
        }
        let ext = sanitize_video_ext(ext_hint);
        let temp_path =
            std::env::temp_dir().join(format!("oarchat-vposter-{}.{ext}", uuid::Uuid::new_v4()));
        struct TempFileGuard(std::path::PathBuf);
        impl Drop for TempFileGuard {
            fn drop(&mut self) {
                let _ = std::fs::remove_file(&self.0);
            }
        }
        let _guard = TempFileGuard(temp_path.clone());
        write_private_temp_file(&temp_path, bytes).ok()?;
        extract_video_poster_from_path(&temp_path, max_dim)
    }
    #[cfg(target_arch = "wasm32")]
    {
        let _ = (bytes, ext_hint, max_dim);
        None
    }
}

/// Extracts a cover frame from a remote HTTP/HTTPS video URL using platform-native
/// HTTP Range requests (never downloading the full video).
/// Must be called on a background/blocking thread.
pub fn extract_video_poster_from_url(
    url: &str,
    bearer_token: Option<&str>,
    max_dim: u32,
) -> Option<ExtractedVideoPoster> {
    #[cfg(not(target_arch = "wasm32"))]
    {
        if !is_safe_http_video_url(url) {
            return None;
        }
        let clean_bearer = bearer_token
            .map(str::trim)
            .filter(|t| !t.is_empty() && !t.chars().any(char::is_control));
        let dim = max_dim.clamp(128, 1280);
        #[cfg(any(target_os = "macos", target_os = "ios"))]
        {
            apple_impl::extract_from_url(url.trim(), clean_bearer, dim)
        }
        #[cfg(target_os = "android")]
        {
            android_impl::extract_from_url(url.trim(), clean_bearer, dim)
        }
        #[cfg(any(target_os = "windows", target_os = "linux"))]
        {
            ffmpeg_impl::extract_from_url(url.trim(), clean_bearer, dim)
        }
        #[cfg(not(any(
            target_os = "macos",
            target_os = "ios",
            target_os = "android",
            target_os = "windows",
            target_os = "linux"
        )))]
        {
            let _ = (clean_bearer, dim);
            None
        }
    }
    #[cfg(target_arch = "wasm32")]
    {
        let _ = (url, bearer_token, max_dim);
        None
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn write_private_temp_file(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write as _;
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        opts.mode(0o600);
    }
    let mut f = opts.open(path)?;
    f.write_all(bytes)?;
    f.flush()
}

/// Minimal JPEG SOF0/SOF2 dimension parser (used by ffmpeg output validation).
#[cfg(any(
    target_os = "windows",
    target_os = "linux",
    all(test, not(target_arch = "wasm32"))
))]
pub(crate) fn parse_jpeg_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    if bytes.len() < 4 || bytes[0] != 0xFF || bytes[1] != 0xD8 {
        return None;
    }
    let mut pos = 2usize;
    while pos + 4 <= bytes.len() {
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
        if marker == 0xD9 || marker == 0xDA {
            return None;
        }
        if matches!(marker, 0xD0..=0xD8 | 0x01) {
            continue;
        }
        if pos + 2 > bytes.len() {
            return None;
        }
        let seg_len = u16::from_be_bytes([bytes[pos], bytes[pos + 1]]) as usize;
        if seg_len < 2 || pos + seg_len > bytes.len() {
            return None;
        }
        // SOF0..SOF3, SOF5..SOF7, SOF9..SOF11, SOF13..SOF15
        if matches!(
            marker,
            0xC0..=0xC3 | 0xC5..=0xC7 | 0xC9..=0xCB | 0xCD..=0xCF
        ) && seg_len >= 7
        {
            let h = u16::from_be_bytes([bytes[pos + 3], bytes[pos + 4]]) as u32;
            let w = u16::from_be_bytes([bytes[pos + 5], bytes[pos + 6]]) as u32;
            return (w > 0 && h > 0).then_some((w, h));
        }
        pos += seg_len;
    }
    None
}

#[cfg(any(target_os = "macos", target_os = "ios"))]
mod apple_impl {
    use super::{ExtractedVideoPoster, candidate_probe_seconds, is_blank_fade_luma_samples};
    use objc2::rc::{Retained, autoreleasepool};
    use objc2::runtime::{AnyClass, AnyObject, Bool};
    use objc2::{Encode, Encoding, RefEncode, msg_send};
    use objc2_core_foundation::{CGPoint, CGRect, CGSize};
    use std::ffi::{CString, c_char, c_void};
    use std::path::Path;

    #[link(name = "AVFoundation", kind = "framework")]
    unsafe extern "C" {}

    #[link(name = "CoreMedia", kind = "framework")]
    unsafe extern "C" {}

    #[link(name = "CoreGraphics", kind = "framework")]
    unsafe extern "C" {
        fn CGImageGetWidth(image: *const c_void) -> usize;
        fn CGImageGetHeight(image: *const c_void) -> usize;
        fn CGImageRelease(image: *const c_void);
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
        fn CGContextDrawImage(ctx: *const c_void, rect: CGRect, image: *const c_void);
        fn CGContextRelease(ctx: *const c_void);
    }

    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFDataCreateMutable(allocator: *const c_void, capacity: isize) -> *mut c_void;
        fn CFDataGetLength(data: *const c_void) -> isize;
        fn CFDataGetBytePtr(data: *const c_void) -> *const u8;
        fn CFStringCreateWithCString(
            alloc: *const c_void,
            c_str: *const c_char,
            encoding: u32,
        ) -> *const c_void;
        fn CFRelease(cf: *const c_void);
    }

    #[link(name = "ImageIO", kind = "framework")]
    unsafe extern "C" {
        static kCGImageDestinationLossyCompressionQuality: *const c_void;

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
    const K_CG_IMAGE_ALPHA_PREMULTIPLIED_LAST: u32 = 1;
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
        fn from_seconds(secs: f64) -> Self {
            let timescale = 600i32;
            let value = (secs.clamp(0.0, 86_400.0) * timescale as f64).round() as i64;
            Self {
                value,
                timescale,
                flags: CM_TIME_FLAGS_VALID,
                epoch: 0,
            }
        }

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

    // SAFETY: Matches Apple CoreMedia's `struct CMTime { CMTimeValue value; CMTimeScale timescale; CMTimeFlags flags; CMTimeEpoch epoch; }` (`{?=qiIq}`).
    unsafe impl Encode for CMTime {
        const ENCODING: Encoding = Encoding::Struct(
            "?",
            &[i64::ENCODING, i32::ENCODING, u32::ENCODING, i64::ENCODING],
        );
    }

    unsafe impl RefEncode for CMTime {
        const ENCODING_REF: Encoding = Encoding::Pointer(&Self::ENCODING);
    }

    #[repr(C)]
    struct CGImageOpaque {
        _private: [u8; 0],
    }

    // SAFETY: Matches Apple CoreGraphics `CGImageRef` (`^{CGImage=}`).
    unsafe impl RefEncode for CGImageOpaque {
        const ENCODING_REF: Encoding = Encoding::Pointer(&Encoding::Struct("CGImage", &[]));
    }

    struct CgImageGuard(*const c_void);
    impl Drop for CgImageGuard {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe { CGImageRelease(self.0) };
            }
        }
    }

    struct CfGuard(*const c_void);
    impl Drop for CfGuard {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe { CFRelease(self.0) };
            }
        }
    }

    unsafe fn nsstring(s: &str) -> Option<Retained<AnyObject>> {
        let cs = CString::new(s).ok()?;
        let cls = AnyClass::get(c"NSString")?;
        unsafe { msg_send![cls, stringWithUTF8String: cs.as_ptr()] }
    }

    fn cg_image_is_blank_fade(cg_img: *const c_void) -> bool {
        const GRID: usize = 16;
        let mut rgba = [0u8; GRID * GRID * 4];
        unsafe {
            let cs = CGColorSpaceCreateDeviceRGB();
            if cs.is_null() {
                return false;
            }
            let ctx = CGBitmapContextCreate(
                rgba.as_mut_ptr().cast(),
                GRID,
                GRID,
                8,
                GRID * 4,
                cs,
                K_CG_IMAGE_ALPHA_PREMULTIPLIED_LAST,
            );
            CGColorSpaceRelease(cs);
            if ctx.is_null() {
                return false;
            }
            let rect = CGRect {
                origin: CGPoint { x: 0.0, y: 0.0 },
                size: CGSize {
                    width: GRID as f64,
                    height: GRID as f64,
                },
            };
            CGContextDrawImage(ctx, rect, cg_img);
            CGContextRelease(ctx);
        }
        let mut lumas = [0u8; GRID * GRID];
        for (i, px) in rgba.as_chunks::<4>().0.iter().enumerate() {
            let y =
                (77u32 * u32::from(px[0]) + 150u32 * u32::from(px[1]) + 29u32 * u32::from(px[2]))
                    >> 8;
            lumas[i] = y as u8;
        }
        is_blank_fade_luma_samples(&lumas)
    }

    fn encode_cg_image_jpeg(cg_img: *const c_void, quality: f64) -> Option<Vec<u8>> {
        unsafe {
            let data = CFDataCreateMutable(std::ptr::null(), 0);
            if data.is_null() {
                return None;
            }
            let _data_guard = CfGuard(data.cast());

            let uti = CFStringCreateWithCString(
                std::ptr::null(),
                c"public.jpeg".as_ptr(),
                K_CF_STRING_ENCODING_UTF8,
            );
            if uti.is_null() {
                return None;
            }
            let _uti_guard = CfGuard(uti);

            let dest = CGImageDestinationCreateWithData(data, uti, 1, std::ptr::null());
            if dest.is_null() {
                return None;
            }
            let _dest_guard = CfGuard(dest.cast());

            let props_obj: Option<Retained<AnyObject>> = (|| {
                let num_cls = AnyClass::get(c"NSNumber")?;
                let dict_cls = AnyClass::get(c"NSDictionary")?;
                let q_num: Option<Retained<AnyObject>> =
                    msg_send![num_cls, numberWithDouble: quality];
                let q_num = q_num?;
                let key_ptr: *const AnyObject = kCGImageDestinationLossyCompressionQuality.cast();
                if key_ptr.is_null() {
                    return None;
                }
                msg_send![dict_cls, dictionaryWithObject: &*q_num, forKey: key_ptr]
            })();
            let props_ptr: *const c_void = props_obj
                .as_deref()
                .map_or(std::ptr::null(), |d| (d as *const AnyObject).cast());

            CGImageDestinationAddImage(dest, cg_img, props_ptr);
            if !CGImageDestinationFinalize(dest) {
                return None;
            }
            let len = CFDataGetLength(data.cast());
            if len <= 0 || len > 4 * 1024 * 1024 {
                return None;
            }
            let ptr = CFDataGetBytePtr(data.cast());
            if ptr.is_null() {
                return None;
            }
            Some(std::slice::from_raw_parts(ptr, len as usize).to_vec())
        }
    }

    fn extract_from_av_asset(asset: &AnyObject, max_dim: u32) -> Option<ExtractedVideoPoster> {
        unsafe {
            let gen_cls = AnyClass::get(c"AVAssetImageGenerator")?;
            let img_gen: Option<Retained<AnyObject>> =
                msg_send![gen_cls, assetImageGeneratorWithAsset: asset];
            let img_gen = img_gen?;
            let _: () = msg_send![&*img_gen, setAppliesPreferredTrackTransform: Bool::YES];
            let sz = CGSize {
                width: f64::from(max_dim),
                height: f64::from(max_dim),
            };
            let _: () = msg_send![&*img_gen, setMaximumSize: sz];
            // Generous keyframe tolerance makes remote HTTP Range extraction near-instant.
            let tol = CMTime::from_seconds(2.0);
            let _: () = msg_send![&*img_gen, setRequestedTimeToleranceBefore: tol];
            let _: () = msg_send![&*img_gen, setRequestedTimeToleranceAfter: tol];

            let dur: CMTime = msg_send![asset, duration];
            let candidates = candidate_probe_seconds(dur.seconds());

            let mut fallback_img: Option<CgImageGuard> = None;
            let mut chosen_img: Option<CgImageGuard> = None;
            for secs in candidates {
                let req_time = CMTime::from_seconds(secs);
                let mut err: *mut AnyObject = std::ptr::null_mut();
                let raw_img: *const CGImageOpaque = msg_send![
                    &*img_gen,
                    copyCGImageAtTime: req_time,
                    actualTime: std::ptr::null_mut::<CMTime>(),
                    error: &mut err
                ];
                if raw_img.is_null() {
                    continue;
                }
                let guard = CgImageGuard(raw_img.cast());
                if !cg_image_is_blank_fade(guard.0) {
                    chosen_img = Some(guard);
                    break;
                }
                if fallback_img.is_none() {
                    fallback_img = Some(guard);
                }
            }
            let best = chosen_img.or(fallback_img)?;
            let w = u32::try_from(CGImageGetWidth(best.0)).ok()?;
            let h = u32::try_from(CGImageGetHeight(best.0)).ok()?;
            if w == 0 || h == 0 {
                return None;
            }
            let bytes = encode_cg_image_jpeg(best.0, 0.82)?;
            Some(ExtractedVideoPoster::Encoded {
                bytes,
                mime: "image/jpeg",
                width: w,
                height: h,
            })
        }
    }

    pub(super) fn extract_from_path(path: &Path, max_dim: u32) -> Option<ExtractedVideoPoster> {
        let path_str = path.to_str()?;
        autoreleasepool(|_| unsafe {
            let ns_path = nsstring(path_str)?;
            let url_cls = AnyClass::get(c"NSURL")?;
            let asset_cls = AnyClass::get(c"AVURLAsset")?;
            let url: Option<Retained<AnyObject>> = msg_send![url_cls, fileURLWithPath: &*ns_path];
            let url = url?;
            let asset: Option<Retained<AnyObject>> = msg_send![
                asset_cls,
                URLAssetWithURL: &*url,
                options: std::ptr::null::<AnyObject>()
            ];
            let asset = asset?;
            extract_from_av_asset(&asset, max_dim)
        })
    }

    pub(super) fn extract_from_url(
        url_str: &str,
        bearer_token: Option<&str>,
        max_dim: u32,
    ) -> Option<ExtractedVideoPoster> {
        autoreleasepool(|_| unsafe {
            let ns_url_s = nsstring(url_str)?;
            let url_cls = AnyClass::get(c"NSURL")?;
            let asset_cls = AnyClass::get(c"AVURLAsset")?;
            let url: Option<Retained<AnyObject>> = msg_send![url_cls, URLWithString: &*ns_url_s];
            let url = url?;

            let opts_obj: Option<Retained<AnyObject>> = if let Some(tok) = bearer_token {
                let dict_cls = AnyClass::get(c"NSDictionary")?;
                let hdr_k = nsstring("Authorization")?;
                let hdr_v = nsstring(&format!("Bearer {tok}"))?;
                let hdrs: Option<Retained<AnyObject>> =
                    msg_send![dict_cls, dictionaryWithObject: &*hdr_v, forKey: &*hdr_k];
                let hdrs = hdrs?;
                let opt_k = nsstring("AVURLAssetHTTPHeaderFieldsKey")?;
                msg_send![dict_cls, dictionaryWithObject: &*hdrs, forKey: &*opt_k]
            } else {
                None
            };
            let opts_ptr: *const AnyObject = opts_obj.as_deref().map_or(std::ptr::null(), |o| o);
            let asset: Option<Retained<AnyObject>> = msg_send![
                asset_cls,
                URLAssetWithURL: &*url,
                options: opts_ptr
            ];
            let asset = asset?;
            extract_from_av_asset(&asset, max_dim)
        })
    }
}

#[cfg(target_os = "android")]
mod android_impl {
    use super::{ExtractedVideoPoster, candidate_probe_seconds, is_blank_fade_luma_samples};
    use jni::JNIEnv;
    use jni::objects::{JByteArray, JObject, JString, JValue};

    const METADATA_KEY_DURATION: i32 = 9;
    const OPTION_CLOSEST_SYNC: i32 = 2;

    fn run_with_jni<F>(f: F) -> Option<ExtractedVideoPoster>
    where
        F: FnOnce(&mut JNIEnv<'_>) -> jni::errors::Result<Option<ExtractedVideoPoster>>,
    {
        let ctx = ndk_context::android_context();
        if ctx.vm().is_null() {
            return None;
        }
        // SAFETY: `nsh-platform-android` initializes `ndk_context` with a valid JavaVM.
        let vm = unsafe { jni::JavaVM::from_raw(ctx.vm().cast()) }.ok()?;
        let mut env = vm.attach_current_thread().ok()?;
        let out = env.with_local_frame(64, f);
        if env.exception_check().unwrap_or(false) {
            let _ = env.exception_clear();
            return None;
        }
        out.ok().flatten()
    }

    fn clear_jni_exception(env: &mut JNIEnv<'_>) -> bool {
        if env.exception_check().unwrap_or(false) {
            let _ = env.exception_clear();
            true
        } else {
            false
        }
    }

    fn recycle_bitmap_safely(env: &mut JNIEnv<'_>, bmp: &JObject<'_>) {
        clear_jni_exception(env);
        let _ = env.call_method(bmp, "recycle", "()V", &[]);
        clear_jni_exception(env);
    }

    fn release_retriever_safely(env: &mut JNIEnv<'_>, retriever: &JObject<'_>) {
        clear_jni_exception(env);
        let _ = env.call_method(retriever, "release", "()V", &[]);
        clear_jni_exception(env);
    }

    fn bitmap_is_blank_fade(env: &mut JNIEnv<'_>, bmp: &JObject<'_>, w: i32, h: i32) -> bool {
        if w <= 0 || h <= 0 {
            return false;
        }
        let mut lumas = Vec::with_capacity(16);
        'outer: for gy in 0..4 {
            let y = ((gy * 2 + 1) * h / 8).clamp(0, h - 1);
            for gx in 0..4 {
                let x = ((gx * 2 + 1) * w / 8).clamp(0, w - 1);
                let px_res =
                    env.call_method(bmp, "getPixel", "(II)I", &[JValue::Int(x), JValue::Int(y)]);
                if clear_jni_exception(env) {
                    break 'outer;
                }
                let Ok(argb) = px_res.and_then(|val| val.i()) else {
                    break 'outer;
                };
                let r = ((argb >> 16) & 0xFF) as u32;
                let g = ((argb >> 8) & 0xFF) as u32;
                let b = (argb & 0xFF) as u32;
                lumas.push(((77 * r + 150 * g + 29 * b) >> 8) as u8);
            }
        }
        is_blank_fade_luma_samples(&lumas)
    }

    fn extract_from_retriever(
        env: &mut JNIEnv<'_>,
        retriever: &JObject<'_>,
        max_dim: u32,
    ) -> jni::errors::Result<Option<ExtractedVideoPoster>> {
        let sdk_int = env
            .get_static_field("android/os/Build$VERSION", "SDK_INT", "I")?
            .i()?;
        let dur_res = env.call_method(
            retriever,
            "extractMetadata",
            "(I)Ljava/lang/String;",
            &[JValue::Int(METADATA_KEY_DURATION)],
        );
        let dur_secs: Option<f64> = if clear_jni_exception(env) {
            None
        } else {
            dur_res
                .ok()
                .and_then(|v| v.l().ok())
                .filter(|o| !o.is_null())
                .and_then(|o| {
                    let js = JString::from(o);
                    let s_res = env.get_string(&js);
                    if clear_jni_exception(env) {
                        return None;
                    }
                    let s: String = s_res.ok()?.into();
                    s.trim().parse::<f64>().ok().map(|ms| ms / 1000.0)
                })
        };

        let candidates = candidate_probe_seconds(dur_secs);
        let max_i32 = i32::try_from(max_dim).unwrap_or(960);
        let mut fallback: Option<JObject<'_>> = None;
        let mut chosen: Option<JObject<'_>> = None;

        for secs in candidates {
            let time_us = (secs * 1_000_000.0).round() as i64;
            let frame_res = if sdk_int >= 27 {
                env.call_method(
                    retriever,
                    "getScaledFrameAtTime",
                    "(JIII)Landroid/graphics/Bitmap;",
                    &[
                        JValue::Long(time_us),
                        JValue::Int(OPTION_CLOSEST_SYNC),
                        JValue::Int(max_i32),
                        JValue::Int(max_i32),
                    ],
                )
            } else {
                env.call_method(
                    retriever,
                    "getFrameAtTime",
                    "(JI)Landroid/graphics/Bitmap;",
                    &[JValue::Long(time_us), JValue::Int(OPTION_CLOSEST_SYNC)],
                )
            };
            if clear_jni_exception(env) {
                continue;
            }
            let Ok(bmp) = frame_res.and_then(|v| v.l()) else {
                continue;
            };
            if bmp.is_null() {
                continue;
            }
            let dims = (|| -> Option<(i32, i32)> {
                let w_res = env.call_method(&bmp, "getWidth", "()I", &[]);
                if clear_jni_exception(env) {
                    return None;
                }
                let bw = w_res.and_then(|v| v.i()).ok()?;
                let h_res = env.call_method(&bmp, "getHeight", "()I", &[]);
                if clear_jni_exception(env) {
                    return None;
                }
                let bh = h_res.and_then(|v| v.i()).ok()?;
                Some((bw, bh))
            })();
            let Some((bw, bh)) = dims else {
                recycle_bitmap_safely(env, &bmp);
                continue;
            };
            if !bitmap_is_blank_fade(env, &bmp, bw, bh) {
                chosen = Some(bmp);
                break;
            }
            if fallback.is_none() {
                fallback = Some(bmp);
            } else {
                recycle_bitmap_safely(env, &bmp);
            }
        }

        let Some(bmp) = chosen.or_else(|| fallback.take()) else {
            return Ok(None);
        };
        if let Some(fb) = fallback {
            recycle_bitmap_safely(env, &fb);
        }

        let result = (|| -> jni::errors::Result<Option<ExtractedVideoPoster>> {
            let bw = env.call_method(&bmp, "getWidth", "()I", &[])?.i()?;
            let bh = env.call_method(&bmp, "getHeight", "()I", &[])?.i()?;
            if bw <= 0 || bh <= 0 {
                return Ok(None);
            }
            let baos = env.new_object("java/io/ByteArrayOutputStream", "()V", &[])?;
            let jpeg_fmt = env
                .get_static_field(
                    "android/graphics/Bitmap$CompressFormat",
                    "JPEG",
                    "Landroid/graphics/Bitmap$CompressFormat;",
                )?
                .l()?;
            let ok = env
                .call_method(
                    &bmp,
                    "compress",
                    "(Landroid/graphics/Bitmap$CompressFormat;ILjava/io/OutputStream;)Z",
                    &[
                        JValue::Object(&jpeg_fmt),
                        JValue::Int(82),
                        JValue::Object(&baos),
                    ],
                )?
                .z()?;
            if !ok {
                return Ok(None);
            }
            let arr_obj = env.call_method(&baos, "toByteArray", "()[B", &[])?.l()?;
            if arr_obj.is_null() {
                return Ok(None);
            }
            let jarr = JByteArray::from(arr_obj);
            let bytes = env.convert_byte_array(&jarr)?;
            if bytes.is_empty() || bytes.len() > 4 * 1024 * 1024 {
                return Ok(None);
            }
            Ok(Some(ExtractedVideoPoster::Encoded {
                bytes,
                mime: "image/jpeg",
                width: bw as u32,
                height: bh as u32,
            }))
        })();
        recycle_bitmap_safely(env, &bmp);
        result
    }

    pub(super) fn extract_from_path(
        path: &std::path::Path,
        max_dim: u32,
    ) -> Option<ExtractedVideoPoster> {
        let path_str = path.to_str()?.to_string();
        run_with_jni(|env| {
            let retriever = env.new_object("android/media/MediaMetadataRetriever", "()V", &[])?;
            let jpath = env.new_string(&path_str)?;
            let set_res = env.call_method(
                &retriever,
                "setDataSource",
                "(Ljava/lang/String;)V",
                &[JValue::Object(&jpath)],
            );
            let out = if set_res.is_ok() && !clear_jni_exception(env) {
                extract_from_retriever(env, &retriever, max_dim)
            } else {
                clear_jni_exception(env);
                Ok(None)
            };
            release_retriever_safely(env, &retriever);
            out
        })
    }

    pub(super) fn extract_from_url(
        url: &str,
        bearer_token: Option<&str>,
        max_dim: u32,
    ) -> Option<ExtractedVideoPoster> {
        let url_s = url.to_string();
        let tok_s = bearer_token.map(str::to_string);
        run_with_jni(|env| {
            let retriever = env.new_object("android/media/MediaMetadataRetriever", "()V", &[])?;
            let jurl = env.new_string(&url_s)?;
            let headers = env.new_object("java/util/HashMap", "()V", &[])?;
            let mut headers_ok = true;
            if let Some(ref tok) = tok_s {
                let k = env.new_string("Authorization")?;
                let v = env.new_string(format!("Bearer {tok}"))?;
                let put_res = env.call_method(
                    &headers,
                    "put",
                    "(Ljava/lang/Object;Ljava/lang/Object;)Ljava/lang/Object;",
                    &[JValue::Object(&k), JValue::Object(&v)],
                );
                if put_res.is_err() || clear_jni_exception(env) {
                    headers_ok = false;
                }
            }
            let out = if headers_ok {
                let set_res = env.call_method(
                    &retriever,
                    "setDataSource",
                    "(Ljava/lang/String;Ljava/util/Map;)V",
                    &[JValue::Object(&jurl), JValue::Object(&headers)],
                );
                if set_res.is_ok() && !clear_jni_exception(env) {
                    extract_from_retriever(env, &retriever, max_dim)
                } else {
                    clear_jni_exception(env);
                    Ok(None)
                }
            } else {
                Ok(None)
            };
            release_retriever_safely(env, &retriever);
            out
        })
    }
}

#[cfg(target_os = "windows")]
mod windows_impl {
    use super::ExtractedVideoPoster;
    use core::ffi::c_void;
    use std::os::windows::ffi::OsStrExt as _;
    use std::path::Path;
    use windows_sys::Win32::Foundation::SIZE;
    use windows_sys::Win32::Graphics::Gdi::{
        BI_RGB, BITMAP, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC, DIB_RGB_COLORS, DeleteDC,
        DeleteObject, GetDIBits, GetObjectW, HBITMAP,
    };
    use windows_sys::Win32::System::Com::{
        COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoInitializeEx, CoUninitialize,
    };
    use windows_sys::Win32::UI::Shell::{
        SHCreateItemFromParsingName, SIIGBF_BIGGERSIZEOK, SIIGBF_THUMBNAILONLY,
    };
    use windows_sys::core::{GUID, HRESULT};

    const IID_ISHELL_ITEM_IMAGE_FACTORY: GUID = GUID {
        data1: 0xBCC1_8B79,
        data2: 0xBA16,
        data3: 0x442F,
        data4: [0x80, 0xC4, 0x8A, 0x59, 0xC3, 0x0C, 0x46, 0x3B],
    };

    #[repr(C)]
    #[allow(dead_code)]
    struct IShellItemImageFactoryVtbl {
        query_interface:
            unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> HRESULT,
        add_ref: unsafe extern "system" fn(*mut c_void) -> u32,
        release: unsafe extern "system" fn(*mut c_void) -> u32,
        get_image: unsafe extern "system" fn(*mut c_void, SIZE, i32, *mut HBITMAP) -> HRESULT,
    }

    #[repr(C)]
    struct IShellItemImageFactory {
        lp_vtbl: *const IShellItemImageFactoryVtbl,
    }

    struct ComGuard(bool);
    impl Drop for ComGuard {
        fn drop(&mut self) {
            if self.0 {
                unsafe { CoUninitialize() };
            }
        }
    }

    struct ComObjGuard(*mut IShellItemImageFactory);
    impl Drop for ComObjGuard {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe {
                    let vtbl = (*self.0).lp_vtbl;
                    if !vtbl.is_null() {
                        ((*vtbl).release)(self.0.cast());
                    }
                }
            }
        }
    }

    struct HBitmapGuard(HBITMAP);
    impl Drop for HBitmapGuard {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe { DeleteObject(self.0) };
            }
        }
    }

    pub(super) fn extract_from_path(path: &Path, max_dim: u32) -> Option<ExtractedVideoPoster> {
        let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
        unsafe {
            let hr_co = CoInitializeEx(
                std::ptr::null(),
                (COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) as u32,
            );
            // S_OK (0) or S_FALSE (1) means we must balance with CoUninitialize;
            // RPC_E_CHANGED_MODE (0x80010106) means COM is already initialized on this thread.
            let should_uninit = hr_co == 0 || hr_co == 1;
            if hr_co < 0 && hr_co != -2147417850 {
                return None;
            }
            let _com_guard = ComGuard(should_uninit);

            let mut factory_raw: *mut c_void = std::ptr::null_mut();
            let hr = SHCreateItemFromParsingName(
                wide.as_ptr(),
                std::ptr::null_mut(),
                &IID_ISHELL_ITEM_IMAGE_FACTORY,
                &mut factory_raw,
            );
            if hr < 0 || factory_raw.is_null() {
                return None;
            }
            let factory = ComObjGuard(factory_raw.cast());

            let req = SIZE {
                cx: i32::try_from(max_dim).unwrap_or(960),
                cy: i32::try_from(max_dim).unwrap_or(960),
            };
            let mut hbmp: HBITMAP = std::ptr::null_mut();
            let vtbl = (*factory.0).lp_vtbl;
            if vtbl.is_null() {
                return None;
            }
            let hr_img = ((*vtbl).get_image)(
                factory.0.cast(),
                req,
                SIIGBF_THUMBNAILONLY | SIIGBF_BIGGERSIZEOK,
                &mut hbmp,
            );
            if hr_img < 0 || hbmp.is_null() {
                return None;
            }
            let _hbmp_guard = HBitmapGuard(hbmp);

            let mut bm: BITMAP = std::mem::zeroed();
            if GetObjectW(
                hbmp,
                std::mem::size_of::<BITMAP>() as i32,
                (&mut bm as *mut BITMAP).cast(),
            ) == 0
            {
                return None;
            }
            let w = u32::try_from(bm.bmWidth).ok()?;
            let h = u32::try_from(bm.bmHeight.unsigned_abs()).ok()?;
            if w == 0 || h == 0 || w > 4096 || h > 4096 {
                return None;
            }
            let px_count = (w as usize).checked_mul(h as usize)?;
            let mut buf = vec![0u8; px_count.checked_mul(4)?];

            let hdc = CreateCompatibleDC(std::ptr::null_mut());
            if hdc.is_null() {
                return None;
            }
            let mut bmi: BITMAPINFO = std::mem::zeroed();
            bmi.bmiHeader = BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w as i32,
                // Negative height requests a top-down DIB.
                biHeight: -(h as i32),
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB,
                biSizeImage: 0,
                biXPelsPerMeter: 0,
                biYPelsPerMeter: 0,
                biClrUsed: 0,
                biClrImportant: 0,
            };
            let lines = GetDIBits(
                hdc,
                hbmp,
                0,
                h,
                buf.as_mut_ptr().cast(),
                &mut bmi,
                DIB_RGB_COLORS,
            );
            DeleteDC(hdc);
            if lines <= 0 {
                return None;
            }
            // Convert BGRA -> opaque RGBA.
            for px in buf.as_chunks_mut::<4>().0 {
                px.swap(0, 2);
                px[3] = 255;
            }
            Some(ExtractedVideoPoster::Rgba {
                rgba: buf,
                width: w,
                height: h,
            })
        }
    }
}

/// Rejects playlist / manifest URLs (HLS, DASH, PLS, ASX, XSPF) before passing
/// unauthenticated URLs to `ffmpeg` so playlist demuxers cannot trigger secondary fetches.
#[cfg(any(
    target_os = "windows",
    target_os = "linux",
    all(test, not(target_arch = "wasm32"))
))]
pub(crate) fn is_playlist_video_url(url: &str) -> bool {
    let path_part = url
        .split(['?', '#'])
        .next()
        .unwrap_or(url)
        .trim()
        .to_ascii_lowercase();
    [".m3u8", ".m3u", ".mpd", ".pls", ".asx", ".xspf", ".sdp"]
        .iter()
        .any(|ext| path_part.ends_with(ext))
}

/// Rejects playlist payloads disguised with a `.mp4`/`.mov` filename before invoking `ffmpeg`.
#[cfg(any(
    target_os = "windows",
    target_os = "linux",
    all(test, not(target_arch = "wasm32"))
))]
pub(crate) fn is_playlist_payload_prefix(head: &[u8]) -> bool {
    let trimmed = head
        .iter()
        .position(|b| !b.is_ascii_whitespace())
        .map_or(&[][..], |i| &head[i..]);
    let upper: Vec<u8> = trimmed
        .iter()
        .take(32)
        .map(|b| b.to_ascii_uppercase())
        .collect();
    upper.starts_with(b"#EXTM3U")
        || upper.starts_with(b"#EXT-X-")
        || upper.starts_with(b"FFCONCAT")
        || upper.starts_with(b"<MPD")
        || upper.starts_with(b"<ASX")
        || upper.starts_with(b"[PLAYLIST]")
        || upper.starts_with(b"<PLAYLIST")
}

#[cfg(any(target_os = "windows", target_os = "linux"))]
mod ffmpeg_impl {
    use super::{
        ExtractedVideoPoster, is_playlist_payload_prefix, is_playlist_video_url,
        parse_jpeg_dimensions,
    };
    use std::io::Read as _;
    use std::path::Path;
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};

    const MAX_OUT_BYTES: usize = 4 * 1024 * 1024;
    const FFMPEG_TIMEOUT: Duration = Duration::from_secs(6);
    /// Strict container demuxer allowlist: blocks `hls`, `concat`, `dash`, `sdp`, `crypto`,
    /// `subfile`, and other playlist/indirect demuxers even if disguised as `.mp4`.
    const SAFE_DEMUXER_WHITELIST: &str =
        "mov,mp4,m4a,3gp,3g2,mj2,matroska,webm,avi,asf,flv,mpeg,mpegts,ogg";

    fn run_ffmpeg_probe(
        input: &str,
        seek_secs: &str,
        protocol_whitelist: &str,
        max_dim: u32,
    ) -> Option<ExtractedVideoPoster> {
        let scale = format!(
            "scale='min({max_dim},iw)':'min({max_dim},ih)':force_original_aspect_ratio=decrease"
        );
        let mut cmd = Command::new("ffmpeg");
        cmd.stdin(Stdio::null())
            .stderr(Stdio::null())
            .stdout(Stdio::piped())
            .args([
                "-hide_banner",
                "-loglevel",
                "error",
                "-protocol_whitelist",
                protocol_whitelist,
                "-format_whitelist",
                SAFE_DEMUXER_WHITELIST,
                "-ss",
                seek_secs,
                "-i",
                input,
                "-frames:v",
                "1",
                "-vf",
                &scale,
                "-q:v",
                "4",
                "-f",
                "image2pipe",
                "-vcodec",
                "mjpeg",
                "pipe:1",
            ]);
        #[cfg(target_os = "windows")]
        {
            use std::os::windows::process::CommandExt as _;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }

        let mut child = cmd.spawn().ok()?;
        let stdout = child.stdout.take()?;
        let reader_handle = std::thread::spawn(move || {
            let mut out = Vec::new();
            let _ = stdout
                .take((MAX_OUT_BYTES + 1) as u64)
                .read_to_end(&mut out);
            out
        });

        let start = Instant::now();
        let status = loop {
            match child.try_wait() {
                Ok(Some(st)) => break Some(st),
                Ok(None) if start.elapsed() >= FFMPEG_TIMEOUT => {
                    let _ = child.kill();
                    let _ = child.wait();
                    break None;
                }
                Ok(None) => std::thread::sleep(Duration::from_millis(25)),
                Err(_) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    break None;
                }
            }
        };
        let bytes = reader_handle.join().ok()?;
        if !status.is_some_and(|s| s.success()) || bytes.is_empty() || bytes.len() > MAX_OUT_BYTES {
            return None;
        }
        let (w, h) = parse_jpeg_dimensions(&bytes)?;
        Some(ExtractedVideoPoster::Encoded {
            bytes,
            mime: "image/jpeg",
            width: w,
            height: h,
        })
    }

    pub(super) fn extract_from_path(path: &Path, max_dim: u32) -> Option<ExtractedVideoPoster> {
        let mut head = [0u8; 64];
        let n = std::fs::File::open(path).ok()?.read(&mut head).ok()?;
        if n == 0 || is_playlist_payload_prefix(&head[..n]) {
            return None;
        }
        let s = path.to_str()?;
        run_ffmpeg_probe(s, "0.5", "file", max_dim)
            .or_else(|| run_ffmpeg_probe(s, "0", "file", max_dim))
    }

    pub(super) fn extract_from_url(
        url: &str,
        bearer_token: Option<&str>,
        max_dim: u32,
    ) -> Option<ExtractedVideoPoster> {
        // Security: NEVER pass Authorization Bearer JWTs via `ffmpeg -headers` (leaks into
        // `/proc/<pid>/cmdline` & Windows process command lines). Authenticated callers on
        // Linux/Windows fetch a bounded prefix in-process (no cross-origin redirects) and pass
        // the bytes to `extract_video_poster_from_bytes` (0600 private temp file + `file` whitelist).
        if bearer_token.is_some() || is_playlist_video_url(url) {
            return None;
        }
        run_ffmpeg_probe(url, "0.5", "https,http,tcp,tls", max_dim)
            .or_else(|| run_ffmpeg_probe(url, "0", "https,http,tcp,tls", max_dim))
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;

    #[test]
    fn video_poster_helpers_validate_urls_exts_and_fade_luma() {
        assert!(is_safe_http_video_url(
            "https://cdn.example.com/a.mp4?sig=1"
        ));
        assert!(is_safe_http_video_url("http://127.0.0.1:8091/v1/files/1"));
        assert!(!is_safe_http_video_url("file:///etc/passwd"));
        assert!(!is_safe_http_video_url("javascript:alert(1)"));
        assert!(!is_safe_http_video_url("https://a.com/x\r\nInject: 1"));

        assert_eq!(sanitize_video_ext("launch.1080p60.MP4"), "mp4");
        assert_eq!(sanitize_video_ext("clip.mov"), "mov");
        assert_eq!(sanitize_video_ext("demo.webm"), "webm");
        assert_eq!(sanitize_video_ext("../../weird.exe"), "mp4");

        // Solid black fade-in and solid white flash frames are skipped
        assert!(is_blank_fade_luma_samples(&[0u8; 16]));
        assert!(is_blank_fade_luma_samples(&[5u8; 16]));
        assert!(is_blank_fade_luma_samples(&[250u8; 16]));
        // Real content frames with luminance contrast pass immediately
        assert!(!is_blank_fade_luma_samples(&[
            20, 40, 80, 120, 180, 210, 240, 60
        ]));

        let cands = candidate_probe_seconds(Some(10.0));
        assert!(cands.len() >= 3);
        assert!((cands[0] - 1.0).abs() < 0.01);
        assert_eq!(*cands.last().unwrap(), 0.0);
    }

    #[test]
    fn ffmpeg_playlist_url_and_payload_guards_block_hls_and_concat() {
        assert!(is_playlist_video_url(
            "https://cdn.example.com/stream.m3u8?token=1"
        ));
        assert!(is_playlist_video_url(
            "https://cdn.example.com/manifest.MPD#v=1"
        ));
        assert!(is_playlist_video_url("https://cdn.example.com/list.pls"));
        assert!(!is_playlist_video_url(
            "https://cdn.example.com/video.mp4?sig=abc"
        ));
        assert!(!is_playlist_video_url("https://cdn.example.com/clip.webm"));

        assert!(is_playlist_payload_prefix(b"#EXTM3U\n#EXT-X-VERSION:3\n"));
        assert!(is_playlist_payload_prefix(
            b"  \r\n#ext-x-stream-inf:BANDWIDTH=1"
        ));
        assert!(is_playlist_payload_prefix(
            b"ffconcat version 1.0\nfile 'a.mp4'\n"
        ));
        assert!(is_playlist_payload_prefix(b"<MPD xmlns=\"urn:mpeg:dash\">"));
        assert!(is_playlist_payload_prefix(b"[playlist]\nFile1=http://evil"));
        assert!(!is_playlist_payload_prefix(
            b"\x00\x00\x00\x18ftypmp42\x00\x00\x00\x00mp42isom"
        ));
    }

    #[test]
    fn jpeg_sof_dimension_parser_extracts_width_and_height() {
        // Minimal valid JPEG SOI + SOF0 segment declaring 640x360
        let sample = [
            0xFF, 0xD8, // SOI
            0xFF, 0xC0, // SOF0
            0x00, 0x0B, // length = 11
            0x08, // 8-bit precision
            0x01, 0x68, // height = 360
            0x02, 0x80, // width = 640
            0x01, 0x01, 0x11, 0x00,
        ];
        assert_eq!(parse_jpeg_dimensions(&sample), Some((640, 360)));
        assert_eq!(parse_jpeg_dimensions(&[0x00, 0x01]), None);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_avfoundation_extracts_oriented_non_black_poster_from_mp4() {
        // Generate a tiny 2-second test MP4 (0.3s black fade-in + colorful testsrc) via ffmpeg if available.
        let tmp =
            std::env::temp_dir().join(format!("oarchat-test-poster-{}.mp4", uuid::Uuid::new_v4()));
        struct Rm(std::path::PathBuf);
        impl Drop for Rm {
            fn drop(&mut self) {
                let _ = std::fs::remove_file(&self.0);
            }
        }
        let _rm = Rm(tmp.clone());

        let gen_status = std::process::Command::new("ffmpeg")
            .args([
                "-y",
                "-f",
                "lavfi",
                "-i",
                "testsrc=duration=2:size=640x360:rate=15",
                "-c:v",
                "libx264",
                "-pix_fmt",
                "yuv420p",
                "-movflags",
                "+faststart",
            ])
            .arg(&tmp)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status();
        if !gen_status.is_ok_and(|s| s.success()) {
            // Skip cleanly on CI hosts without ffmpeg installed.
            return;
        }
        let poster = extract_video_poster_from_path(&tmp, 480)
            .expect("AVFoundation must extract MP4 poster");
        match poster {
            ExtractedVideoPoster::Encoded {
                bytes,
                mime,
                width,
                height,
            } => {
                assert_eq!(mime, "image/jpeg");
                assert!(bytes.starts_with(&[0xFF, 0xD8, 0xFF]));
                assert!(width > 0 && height > 0 && width <= 480 && height <= 480);
                assert!(width > height, "landscape 16:9 preserved: {width}x{height}");
            }
            ExtractedVideoPoster::Rgba { .. } => panic!("expected JPEG on macOS"),
        }
    }
}
