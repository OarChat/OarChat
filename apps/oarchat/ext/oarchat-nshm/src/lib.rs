//! Pure Rust NSH Native Module (`oarchat-nshm`) consolidating platform glue.

pub mod apns;
pub mod auth_session;
pub mod fcm;
pub mod media_picker;
pub mod notebook_context_menu;
pub mod notebook_vault_key;
pub mod share;
pub mod video_poster;
pub use apns::{
    ApnsDeviceRegistration, clear_cached_apns_registration, current_ios_apns_registration,
    detect_apns_environment_from_mobileprovision, encode_apns_token_hex, install_ios_push_handlers,
    is_ios_ws_connected, next_apns_registration, record_apns_registration, set_ios_ws_connected,
    start_ios_apns_registration,
};
pub use auth_session::{NativeAuthSessionResult, start_in_app_auth_session};
pub use fcm::{
    FcmDeviceRegistration, PushDeepLinkTarget, clear_cached_fcm_registration,
    current_android_fcm_registration, enqueue_push_deep_link, install_android_push_handlers,
    is_android_fcm_unavailable, next_fcm_registration, next_push_deep_link,
    parse_push_deep_link_extras, record_fcm_registration, start_android_fcm_registration,
};
pub use media_picker::{
    IosExternalPickerSlot, NativeCameraMode, NativeCameraOutcome, NativeMediaPickerOptions,
    NativeMediaProgress, NativePickedMedia, acquire_ios_external_picker_slot,
    capture_native_camera, cleanup_staging_file, compress_image_bytes_standard,
    compress_staged_media_standard, is_native_camera_supported, is_native_media_picker_supported,
    native_camera_requires_mode_choice, open_app_permission_settings, pick_native_media,
    pick_native_media_with_progress, rotate_image_bytes_original, rotate_staged_image_original,
    sweep_stale_staging_files, wait_for_ios_presentation_settled,
};
pub use notebook_context_menu::{
    NativeTextSelection, install_notebook_context_menu_bridge,
    take_recent_notebook_native_selection, take_recent_notebook_native_selection_for,
};
pub use notebook_vault_key::{
    authenticate_biometrics, clear_all_ram_notebook_keys, clear_notebook_master_key,
    has_saved_notebook_master_key, is_biometric_available, load_notebook_master_key,
    save_notebook_master_key,
};
pub use share::{
    AndroidApkInstallOutcome, NativeShareResult, VerifiedGalleryMedia,
    copy_image_bytes_to_clipboard, copy_local_image_to_clipboard,
    detect_verified_gallery_media_from_bytes, export_document_to_user,
    launch_android_apk_installer, probe_verified_gallery_media_file, save_media_to_photos,
    share_local_file, validate_android_apk_path,
};
pub use video_poster::{
    ExtractedVideoPoster, extract_video_poster_from_bytes, extract_video_poster_from_path,
    extract_video_poster_from_url,
};

use oarchat_core::{
    CoreError, CoreResult, CredentialStore, ParsedOarChatLink, StoredCredentials,
    parse_oarchat_link,
};
use oarchat_ui::WindowChromeInsets;
use serde::{Deserialize, Serialize};
#[cfg(not(target_arch = "wasm32"))]
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};

static IN_MEMORY_CREDENTIAL_TEST_MODE: AtomicBool = AtomicBool::new(false);

/// Forces `PlatformCredentialStore` and `notebook_vault_key` to stay strictly in-memory
/// (never reading, writing, or deleting host OS Keychain entries). Call from downstream
/// crate test suites where `oarchat-nshm` itself is compiled without `#[cfg(test)]`.
pub fn enable_in_memory_credential_test_mode() {
    IN_MEMORY_CREDENTIAL_TEST_MODE.store(true, Ordering::SeqCst);
}

pub fn is_in_memory_credential_test_mode() -> bool {
    cfg!(test) || IN_MEMORY_CREDENTIAL_TEST_MODE.load(Ordering::SeqCst)
}

pub struct LegacyUpgradeIdentifiers;
#[allow(dead_code)]
type Ids = LegacyUpgradeIdentifiers;
macro_rules! st {
    ($e:expr; $($m:ident $(($($a:tt)*))?),+ $(,)?) => {{ #[allow(unused_mut)] let mut v = $e; $(let v = v.$m($($($a)*)?);)+ v }};
}
macro_rules! str_consts { ($($k:ident = $v:literal;)+) => { $(pub const $k: &'static str = $v;)+ }; }
impl LegacyUpgradeIdentifiers {
    str_consts! {
        MACOS_BUNDLE_ID = "com.omachat.omachatApp"; IOS_BUNDLE_ID = "com.oarchat.app";
        ANDROID_APPLICATION_ID = "com.omachat.omachat_app"; ANDROID_KEYSTORE_ALIAS = "oarchat_session_aes_gcm_key";
        CUSTOM_URL_SCHEME = "oarchat"; LEGACY_SESSION_BUNDLE_KEY = "oarchat.session.bundle";
        LEGACY_TOKEN_KEY = "oarchat.token"; SESSION_V2_ACCOUNT = "oarchat.session.v2";
    }
}
#[cfg(any(
    target_os = "macos",
    target_os = "ios",
    target_os = "linux",
    target_os = "android"
))]
const ACCTS: [&str; 3] = [
    Ids::SESSION_V2_ACCOUNT,
    Ids::LEGACY_SESSION_BUNDLE_KEY,
    Ids::LEGACY_TOKEN_KEY,
];

macro_rules! def_backends {
    ($($v:ident => $n:literal);+ $(;)?) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
        pub enum VideoPlaybackBackend { $($v),+ }
        impl VideoPlaybackBackend {
            pub const fn display_name(self) -> &'static str { match self { $(Self::$v => $n),+ } }
        }
    };
}

def_backends! {
    AvPlayerNative => "AVPlayer (Native)";
    MediaFoundationOrLibmpv => "Media Foundation / libmpv";
    GStreamerOrLibmpv => "GStreamer / libmpv";
    ExoPlayerNative => "ExoPlayer (Native)";
    Html5VideoElement => "HTML5 Video";
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DisplayRefreshMode {
    pub mode_id: i32,
    pub physical_width: i32,
    pub physical_height: i32,
    pub refresh_rate: f32,
}

/// Picks the highest refresh-rate display mode (e.g. 120Hz / 144Hz / 165Hz / 240Hz)
/// that preserves the display's current physical resolution `(cur_w, cur_h)` and
/// strictly improves on `cur_hz` by > 0.5Hz.
pub fn select_highest_refresh_mode(
    cur_w: i32,
    cur_h: i32,
    cur_hz: f32,
    modes: &[DisplayRefreshMode],
) -> Option<DisplayRefreshMode> {
    if cur_w <= 0 || cur_h <= 0 || !cur_hz.is_finite() {
        return None;
    }
    let mut best: Option<DisplayRefreshMode> = None;
    for &m in modes {
        if m.physical_width != cur_w
            || m.physical_height != cur_h
            || !m.refresh_rate.is_finite()
            || m.refresh_rate <= cur_hz + 0.5
        {
            continue;
        }
        if best.is_none_or(|b| m.refresh_rate > b.refresh_rate + 0.01) {
            best = Some(m);
        }
    }
    best
}

/// Requests the highest native display refresh rate supported by the host screen
/// (up to 120Hz ProMotion / 144Hz / 165Hz / 240Hz) without changing resolution.
///
/// - **Android**: selects the highest same-resolution `Display.Mode` on the active
///   `Activity`'s `Window` (`preferredDisplayModeId` + `preferredRefreshRate`) so
///   OEM ROMs do not throttle the app to 60Hz. Must be called inside
///   `nsh_core::prelude::run_on_main_thread`.
/// - **macOS / iOS**: NSH's `CADisplayLink` already requests `maximumFramesPerSecond`
///   (with `CADisableMinimumFrameDurationOnPhone = true` in `nsh.json` for iOS).
/// - **Web / Windows / Linux**: native VSync / `requestAnimationFrame` follows the
///   display's configured refresh rate automatically.
pub fn enable_high_refresh_rate_display() -> Option<f32> {
    #[cfg(target_os = "android")]
    {
        android_display::request_highest_refresh_rate()
    }
    #[cfg(not(target_os = "android"))]
    {
        None
    }
}

#[cfg(target_os = "android")]
mod android_display {
    use super::{DisplayRefreshMode, select_highest_refresh_mode};
    use jni::JNIEnv;
    use jni::objects::{JObject, JObjectArray, JValue};

    pub(super) fn request_highest_refresh_rate() -> Option<f32> {
        let ctx = ndk_context::android_context();
        if ctx.vm().is_null() {
            return None;
        }
        // SAFETY: `nsh-platform-android` initializes `ndk_context` with a valid JavaVM.
        let vm = unsafe { jni::JavaVM::from_raw(ctx.vm().cast()) }.ok()?;
        let mut env = vm.attach_current_thread().ok()?;
        let res = env.with_local_frame(64, apply_on_presenting_activity);
        if env.exception_check().unwrap_or(false) {
            let _ = env.exception_clear();
            return None;
        }
        res.ok().flatten()
    }

    fn apply_on_presenting_activity(env: &mut JNIEnv<'_>) -> jni::errors::Result<Option<f32>> {
        let Some(activity_ref) = nsh::presenting_activity(env)? else {
            return Ok(None);
        };
        let activity = activity_ref.as_obj();
        let window = env
            .call_method(activity, "getWindow", "()Landroid/view/Window;", &[])?
            .l()?;
        if window.is_null() {
            return Ok(None);
        }
        let sdk_int = env
            .get_static_field("android/os/Build$VERSION", "SDK_INT", "I")?
            .i()?;
        let display = if sdk_int >= 30 {
            env.call_method(activity, "getDisplay", "()Landroid/view/Display;", &[])?
                .l()?
        } else {
            let wm = env
                .call_method(
                    activity,
                    "getWindowManager",
                    "()Landroid/view/WindowManager;",
                    &[],
                )?
                .l()?;
            if wm.is_null() {
                return Ok(None);
            }
            env.call_method(&wm, "getDefaultDisplay", "()Landroid/view/Display;", &[])?
                .l()?
        };
        if display.is_null() {
            return Ok(None);
        }
        let cur_mode = env
            .call_method(&display, "getMode", "()Landroid/view/Display$Mode;", &[])?
            .l()?;
        if cur_mode.is_null() {
            return Ok(None);
        }
        let cur_w = env
            .call_method(&cur_mode, "getPhysicalWidth", "()I", &[])?
            .i()?;
        let cur_h = env
            .call_method(&cur_mode, "getPhysicalHeight", "()I", &[])?
            .i()?;
        let cur_hz = env
            .call_method(&cur_mode, "getRefreshRate", "()F", &[])?
            .f()?;

        let modes_obj = env
            .call_method(
                &display,
                "getSupportedModes",
                "()[Landroid/view/Display$Mode;",
                &[],
            )?
            .l()?;
        if modes_obj.is_null() {
            return Ok(None);
        }
        let modes_arr = JObjectArray::from(modes_obj);
        let len = env.get_array_length(&modes_arr)?;
        let mut parsed = Vec::with_capacity(len.max(0) as usize);
        for i in 0..len {
            let item: JObject<'_> = env.get_object_array_element(&modes_arr, i)?;
            if item.is_null() {
                continue;
            }
            let mode_id = env.call_method(&item, "getModeId", "()I", &[])?.i()?;
            let physical_width = env
                .call_method(&item, "getPhysicalWidth", "()I", &[])?
                .i()?;
            let physical_height = env
                .call_method(&item, "getPhysicalHeight", "()I", &[])?
                .i()?;
            let refresh_rate = env.call_method(&item, "getRefreshRate", "()F", &[])?.f()?;
            parsed.push(DisplayRefreshMode {
                mode_id,
                physical_width,
                physical_height,
                refresh_rate,
            });
            let _ = env.delete_local_ref(item);
        }

        let Some(best) = select_highest_refresh_mode(cur_w, cur_h, cur_hz, &parsed) else {
            return Ok(Some(cur_hz));
        };
        let attrs = env
            .call_method(
                &window,
                "getAttributes",
                "()Landroid/view/WindowManager$LayoutParams;",
                &[],
            )?
            .l()?;
        if attrs.is_null() {
            return Ok(None);
        }
        env.set_field(
            &attrs,
            "preferredDisplayModeId",
            "I",
            JValue::Int(best.mode_id),
        )?;
        env.set_field(
            &attrs,
            "preferredRefreshRate",
            "F",
            JValue::Float(best.refresh_rate),
        )?;
        env.call_method(
            &window,
            "setAttributes",
            "(Landroid/view/WindowManager$LayoutParams;)V",
            &[JValue::Object(&attrs)],
        )?;
        Ok(Some(best.refresh_rate))
    }
}

pub const fn platform_window_chrome_insets() -> WindowChromeInsets {
    #[cfg(target_os = "macos")]
    return WindowChromeInsets::macos_windowed(69.0);
    #[cfg(any(target_os = "windows", target_os = "linux"))]
    return WindowChromeInsets::windows_app_controls();
    #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
    WindowChromeInsets::linux_ssd()
}

pub const fn active_video_backend() -> VideoPlaybackBackend {
    #[cfg(any(target_os = "macos", target_os = "ios"))]
    return VideoPlaybackBackend::AvPlayerNative;
    #[cfg(target_os = "windows")]
    return VideoPlaybackBackend::MediaFoundationOrLibmpv;
    #[cfg(target_os = "linux")]
    return VideoPlaybackBackend::GStreamerOrLibmpv;
    #[cfg(target_os = "android")]
    return VideoPlaybackBackend::ExoPlayerNative;
    #[cfg(target_arch = "wasm32")]
    VideoPlaybackBackend::Html5VideoElement
}

#[cfg(not(target_arch = "wasm32"))]
fn non_empty_env(k: &str) -> Option<String> {
    st!(std::env::var(k).ok(); map(|v| v.trim().to_string()), filter(|v| !v.is_empty()))
}

/// Marks a persistent cache directory/file excluded from iCloud / Time Machine
/// backups on Apple platforms (App Store Guideline 2.23) while keeping it
/// inside `Application Support` so OS app updates and storage sweeps do not
/// wipe cached media. No-op on non-Apple platforms.
#[cfg(not(target_arch = "wasm32"))]
pub fn exclude_path_from_backup(path: &std::path::Path) {
    #[cfg(any(target_os = "macos", target_os = "ios"))]
    {
        use objc2::msg_send;
        use objc2::rc::Retained;
        use objc2::runtime::{AnyClass, AnyObject, Bool};
        use std::ffi::CString;

        let Some(path_str) = path.to_str() else {
            return;
        };
        let Ok(c_path) = CString::new(path_str) else {
            return;
        };
        unsafe {
            let (Some(ns_str_cls), Some(ns_url_cls), Some(ns_num_cls)) = (
                AnyClass::get(c"NSString"),
                AnyClass::get(c"NSURL"),
                AnyClass::get(c"NSNumber"),
            ) else {
                return;
            };
            let ns_path: Option<Retained<AnyObject>> =
                msg_send![ns_str_cls, stringWithUTF8String: c_path.as_ptr()];
            let Some(ns_path) = ns_path else {
                return;
            };
            let url: Option<Retained<AnyObject>> = msg_send![
                ns_url_cls,
                fileURLWithPath: &*ns_path,
                isDirectory: Bool::new(path.is_dir())
            ];
            let Some(url) = url else {
                return;
            };
            let yes_num: Option<Retained<AnyObject>> =
                msg_send![ns_num_cls, numberWithBool: Bool::YES];
            let Some(yes_num) = yes_num else {
                return;
            };
            let key_str: Option<Retained<AnyObject>> = msg_send![
                ns_str_cls,
                stringWithUTF8String: c"NSURLIsExcludedFromBackupKey".as_ptr()
            ];
            let Some(key_str) = key_str else {
                return;
            };
            let mut err: *mut AnyObject = std::ptr::null_mut();
            let _: Bool = msg_send![
                &*url,
                setResourceValue: &*yes_num,
                forKey: &*key_str,
                error: &mut err
            ];
        }
    }
    #[cfg(not(any(target_os = "macos", target_os = "ios")))]
    {
        let _ = path;
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub fn platform_app_data_dir() -> Option<PathBuf> {
    if let Some(d) = non_empty_env("OARCHAT_DATA_DIR") {
        return Some(d.into());
    }
    let home = std::env::var("HOME").ok();
    #[cfg(any(target_os = "macos", target_os = "ios"))]
    if let Some(h) = &home {
        let id = if cfg!(target_os = "macos") {
            Ids::MACOS_BUNDLE_ID
        } else {
            Ids::IOS_BUNDLE_ID
        };
        return Some(format!("{h}/Library/Application Support/{id}").into());
    }
    #[cfg(target_os = "windows")]
    if let Ok(b) = std::env::var("LOCALAPPDATA").or_else(|_| std::env::var("APPDATA")) {
        return Some(PathBuf::from(b).join("OarChat"));
    }
    #[cfg(target_os = "android")]
    {
        if let Some(d) = android_keystore::app_files_dir() {
            return Some(d);
        }
        if let Some(d) = non_empty_env("ANDROID_DATA_DIR").or_else(|| non_empty_env("FILESDIR")) {
            return Some(d.into());
        }
        let p = PathBuf::from(format!(
            "/data/user/0/{}/files",
            Ids::ANDROID_APPLICATION_ID
        ));
        if p.exists() || p.parent().is_some_and(|x| x.exists()) {
            return Some(p);
        }
    }
    #[cfg(target_os = "linux")]
    if let Some(d) = non_empty_env("XDG_DATA_HOME")
        .or_else(|| home.as_ref().map(|h| format!("{h}/.local/share")))
    {
        return Some(format!("{d}/oarchat").into());
    }
    home.map(|h| PathBuf::from(h).join(".oarchat"))
}

/// Copies a single regular (non-symlink) file from `src` to `dst` if `dst` does not yet
/// exist, writing atomically through a `0o600` temp file + `sync_all()` + `rename` and
/// enforcing `0o700` on created parent directories.
#[cfg(not(target_arch = "wasm32"))]
fn copy_regular_file_if_missing(src: &std::path::Path, dst: &std::path::Path) -> bool {
    use std::io::Write;
    static TMP_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

    let Ok(meta) = std::fs::symlink_metadata(src) else {
        return false;
    };
    if !meta.file_type().is_file() || dst.symlink_metadata().is_ok() {
        return false;
    }
    let Some(parent) = dst.parent() else {
        return false;
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
        let mut builder = std::fs::DirBuilder::new();
        builder.recursive(true).mode(0o700);
        if builder.create(parent).is_err() {
            return false;
        }
        let _ = std::fs::set_permissions(parent, std::fs::Permissions::from_mode(0o700));
    }
    #[cfg(not(unix))]
    if std::fs::create_dir_all(parent).is_err() {
        return false;
    }

    let Ok(mut src_file) = std::fs::File::open(src) else {
        return false;
    };
    let base_name = dst
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("migrated");
    let seq = TMP_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let tmp_path = parent.join(format!(
        ".{base_name}.migrate.{}.{seq}.tmp",
        std::process::id()
    ));

    let mut open_opts = std::fs::OpenOptions::new();
    open_opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        open_opts.mode(0o600);
    }
    let Ok(mut tmp_file) = open_opts.open(&tmp_path) else {
        return false;
    };
    if std::io::copy(&mut src_file, &mut tmp_file).is_err()
        || tmp_file.flush().is_err()
        || tmp_file.sync_all().is_err()
    {
        drop(tmp_file);
        let _ = std::fs::remove_file(&tmp_path);
        return false;
    }
    drop(tmp_file);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&tmp_path, std::fs::Permissions::from_mode(0o600));
    }
    if dst.symlink_metadata().is_ok() {
        let _ = std::fs::remove_file(&tmp_path);
        return false;
    }
    if std::fs::rename(&tmp_path, dst).is_err() {
        let _ = std::fs::remove_file(&tmp_path);
        return false;
    }
    true
}

#[cfg(not(target_arch = "wasm32"))]
const SANDBOX_STORAGE_MERGED_MARKER_KEY: &str = "oarchat.sandbox_storage_merged.v1";

/// Reads an NSH `FileStorage` directory (`storage.json` + optional incremental
/// `storage.log` / `storage.json.log`), refusing symlinks and returning `None`
/// if no regular storage file exists or the base JSON cannot be parsed.
#[cfg(not(target_arch = "wasm32"))]
fn read_nsh_storage_map(
    dir: &std::path::Path,
) -> Option<std::collections::BTreeMap<String, String>> {
    let json_path = dir.join("storage.json");
    let mut entries = std::collections::BTreeMap::<String, String>::new();
    let mut found_any = false;

    match std::fs::symlink_metadata(&json_path) {
        Ok(meta) if meta.file_type().is_file() => {
            found_any = true;
            let bytes = std::fs::read(&json_path).ok()?;
            entries = serde_json::from_slice(&bytes).ok()?;
        }
        Ok(_) => return None,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(_) => return None,
    }

    for log_name in ["storage.log", "storage.json.log"] {
        let log_path = dir.join(log_name);
        match std::fs::symlink_metadata(&log_path) {
            Ok(meta) if meta.file_type().is_file() => {
                found_any = true;
                let Ok(bytes) = std::fs::read(&log_path) else {
                    return None;
                };
                let mut pos = 0usize;
                while let Some(end) = bytes[pos..].iter().position(|&b| b == b'\n') {
                    let line = &bytes[pos..pos + end];
                    let Ok(fields) = serde_json::from_slice::<Vec<String>>(line) else {
                        break;
                    };
                    let mut it = fields.into_iter();
                    match (it.next().as_deref(), it.next(), it.next(), it.next()) {
                        (Some("set"), Some(k), Some(v), None) => {
                            entries.insert(k, v);
                        }
                        (Some("remove"), Some(k), None, None) => {
                            entries.remove(&k);
                        }
                        (Some("clear"), None, None, None) => {
                            entries.clear();
                        }
                        _ => break,
                    }
                    pos += end + 1;
                }
            }
            Ok(_) => return None,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => return None,
        }
    }

    found_any.then_some(entries)
}

#[cfg(not(target_arch = "wasm32"))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct SandboxEmojiRecord {
    emoji: String,
    count: u32,
    last_used_ms: i64,
}

#[cfg(not(target_arch = "wasm32"))]
const SANDBOX_STORAGE_MIGRATED_SIDECAR: &str = ".oarchat_sandbox_storage_migrated";

#[cfg(not(target_arch = "wasm32"))]
fn is_zero_i64(v: &i64) -> bool {
    *v == 0
}

#[cfg(not(target_arch = "wasm32"))]
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
struct SandboxEmojiMemory {
    #[serde(default)]
    v: u8,
    #[serde(default)]
    skin_tone: String,
    #[serde(default, skip_serializing_if = "is_zero_i64")]
    skin_tone_updated_ms: i64,
    #[serde(default)]
    items: Vec<SandboxEmojiRecord>,
}

/// Idempotently merges a legacy sandbox `oarchat.pref.emoji_memory.*` JSON payload into
/// an existing unsandboxed payload, keeping `max(count)` (capped at 10,000) and
/// `max(last_used_ms)` per emoji while respecting `skin_tone_updated_ms` resets to `""`.
#[cfg(not(target_arch = "wasm32"))]
fn merge_sandbox_emoji_memory_json(dst_raw: &str, src_raw: &str) -> Option<String> {
    let dst: SandboxEmojiMemory = serde_json::from_str(dst_raw).ok()?;
    let src: SandboxEmojiMemory = serde_json::from_str(src_raw).ok()?;
    let mut merged_items = dst.items.clone();
    let mut changed = false;

    for rec in src.items {
        let glyph = rec.emoji.trim();
        if glyph.is_empty() || rec.count == 0 {
            continue;
        }
        let capped_count = rec.count.min(10_000);
        if let Some(ex) = merged_items.iter_mut().find(|x| x.emoji == glyph) {
            let next_count = ex.count.max(capped_count).min(10_000);
            let next_ts = ex.last_used_ms.max(rec.last_used_ms);
            if next_count != ex.count || next_ts != ex.last_used_ms {
                ex.count = next_count;
                ex.last_used_ms = next_ts;
                changed = true;
            }
        } else {
            merged_items.push(SandboxEmojiRecord {
                emoji: glyph.to_string(),
                count: capped_count,
                last_used_ms: rec.last_used_ms,
            });
            changed = true;
        }
    }

    let (next_skin_tone, next_skin_tone_updated_ms) = if (dst.skin_tone.is_empty()
        && dst.skin_tone_updated_ms == 0
        && !src.skin_tone.is_empty())
        || src.skin_tone_updated_ms > dst.skin_tone_updated_ms
    {
        if src.skin_tone != dst.skin_tone || src.skin_tone_updated_ms != dst.skin_tone_updated_ms {
            changed = true;
        }
        (src.skin_tone, src.skin_tone_updated_ms)
    } else {
        (dst.skin_tone, dst.skin_tone_updated_ms)
    };

    if !changed {
        return None;
    }

    if merged_items.len() > 32 {
        merged_items.sort_by(|a, b| {
            b.last_used_ms
                .cmp(&a.last_used_ms)
                .then_with(|| b.count.cmp(&a.count))
        });
        merged_items.truncate(32);
    }

    let payload = SandboxEmojiMemory {
        v: dst.v.max(src.v).max(1),
        skin_tone: next_skin_tone,
        skin_tone_updated_ms: next_skin_tone_updated_ms,
        items: merged_items,
    };
    serde_json::to_string(&payload).ok()
}

#[cfg(not(target_arch = "wasm32"))]
fn write_sandbox_storage_migrated_sidecar(dst_dir: &std::path::Path) {
    use std::io::Write;
    let marker = dst_dir.join(SANDBOX_STORAGE_MIGRATED_SIDECAR);
    if marker.symlink_metadata().is_ok() {
        return;
    }
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    if let Ok(mut f) = opts.open(&marker) {
        let _ = f.write_all(b"1\n");
        let _ = f.sync_all();
    }
}

/// Atomically writes compacted `entries` to `dst_dir/storage.json` (`0o600` + `sync_all` +
/// `rename`), syncs the parent directory on Unix, and removes any replayed `storage.log` /
/// `storage.json.log` sidecars once `storage.json` is durably in place.
#[cfg(not(target_arch = "wasm32"))]
fn write_nsh_storage_map_atomic(
    dst_dir: &std::path::Path,
    entries: &std::collections::BTreeMap<String, String>,
) -> bool {
    use std::io::Write;
    static STORAGE_TMP_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

    let dst_json = dst_dir.join("storage.json");
    if let Ok(meta) = std::fs::symlink_metadata(&dst_json)
        && !meta.file_type().is_file()
    {
        return false;
    }
    let Ok(bytes) = serde_json::to_vec(entries) else {
        return false;
    };
    let seq = STORAGE_TMP_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let tmp_path = dst_dir.join(format!(
        ".storage.json.merge.{}.{seq}.tmp",
        std::process::id()
    ));
    let mut open_opts = std::fs::OpenOptions::new();
    open_opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        open_opts.mode(0o600);
    }
    let Ok(mut tmp_file) = open_opts.open(&tmp_path) else {
        return false;
    };
    if tmp_file.write_all(&bytes).is_err()
        || tmp_file.flush().is_err()
        || tmp_file.sync_all().is_err()
    {
        drop(tmp_file);
        let _ = std::fs::remove_file(&tmp_path);
        return false;
    }
    drop(tmp_file);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&tmp_path, std::fs::Permissions::from_mode(0o600));
    }
    if std::fs::rename(&tmp_path, &dst_json).is_err() {
        let _ = std::fs::remove_file(&tmp_path);
        return false;
    }
    #[cfg(unix)]
    if let Ok(dir_fd) = std::fs::File::open(dst_dir) {
        let _ = dir_fd.sync_all();
    }
    for log_name in ["storage.log", "storage.json.log"] {
        let p = dst_dir.join(log_name);
        if std::fs::symlink_metadata(&p).is_ok_and(|m| m.file_type().is_file()) {
            let _ = std::fs::remove_file(&p);
        }
    }
    true
}

/// One-time, idempotent preference merge when `dst_dir` already has an NSH `FileStorage`
/// (for example from an earlier unsandboxed/dev run or a pre-fix v1.0.7 launch) while the
/// legacy macOS App Sandbox container still holds user preferences such as
/// `oarchat.pref.emoji_memory.*`, `oarchat.pref.notebook_auto_lock_mins`, or custom shortcuts.
#[cfg(not(target_arch = "wasm32"))]
fn merge_sandbox_storage_prefs_if_needed(
    src_dir: &std::path::Path,
    dst_dir: &std::path::Path,
) -> usize {
    if dst_dir
        .join(SANDBOX_STORAGE_MIGRATED_SIDECAR)
        .symlink_metadata()
        .is_ok()
    {
        return 0;
    }
    let Some(mut dst_map) = read_nsh_storage_map(dst_dir) else {
        return 0;
    };
    if dst_map
        .get(SANDBOX_STORAGE_MERGED_MARKER_KEY)
        .is_some_and(|v| v == "1")
    {
        return 0;
    }
    let Some(src_map) = read_nsh_storage_map(src_dir) else {
        return 0;
    };

    let mut merged = 0usize;
    for (k, src_val) in src_map {
        if k.starts_with("oarchat.pref.emoji_memory.") {
            match dst_map.get(&k) {
                None => {
                    dst_map.insert(k, src_val);
                    merged += 1;
                }
                Some(dst_val) => {
                    if let Some(next_val) = merge_sandbox_emoji_memory_json(dst_val, &src_val) {
                        dst_map.insert(k, next_val);
                        merged += 1;
                    }
                }
            }
        } else if k.starts_with("oarchat.pref.") && !dst_map.contains_key(&k) {
            dst_map.insert(k, src_val);
            merged += 1;
        }
    }
    // Always persist the one-time marker once `src_map` has been inspected — even when
    // `merged == 0` — so subsequent cold starts don't re-read both directories forever and
    // resetting a preference to default via `remove_item` never resurrects stale sandbox values.
    dst_map.insert(
        SANDBOX_STORAGE_MERGED_MARKER_KEY.to_string(),
        "1".to_string(),
    );
    if write_nsh_storage_map_atomic(dst_dir, &dst_map) {
        merged
    } else {
        0
    }
}

/// Migrates local SQLite cache (`oarchat_nsh.sqlite` + WAL sidecar, omitting `-shm` so SQLite
/// rebuilds it cleanly), NSH `FileStorage` (`storage.json` + `storage.log` / `storage.json.log`),
/// and updater preferences (`updates/oarchat-updater.json`) from a prior macOS App Sandbox
/// container (`src_dir`) into the unsandboxed application support directory (`dst_dir`) without
/// overwriting existing destination files or deleting originals. When destination `FileStorage`
/// already exists, performs a one-time idempotent merge of legacy `oarchat.pref.*` keys
/// (including `oarchat.pref.emoji_memory.*`).
#[cfg(not(target_arch = "wasm32"))]
pub fn migrate_sandbox_data_files(src_dir: &std::path::Path, dst_dir: &std::path::Path) -> usize {
    if src_dir == dst_dir {
        return 0;
    }
    let Ok(src_meta) = std::fs::symlink_metadata(src_dir) else {
        return 0;
    };
    if !src_meta.file_type().is_dir() {
        return 0;
    }
    let mut migrated = 0usize;
    let src_db = src_dir.join("oarchat_nsh.sqlite");
    let dst_db = dst_dir.join("oarchat_nsh.sqlite");
    let dst_wal = dst_dir.join("oarchat_nsh.sqlite-wal");
    if dst_db.symlink_metadata().is_err()
        && src_db
            .symlink_metadata()
            .is_ok_and(|m| m.file_type().is_file())
    {
        // Copy `-wal` BEFORE the main SQLite DB (and omit `-shm`) so SQLite never opens
        // a migrated database missing its uncheckpointed WAL frames.
        let wal_copied =
            copy_regular_file_if_missing(&src_dir.join("oarchat_nsh.sqlite-wal"), &dst_wal);
        if copy_regular_file_if_missing(&src_db, &dst_db) {
            migrated += 1;
            if wal_copied {
                migrated += 1;
            }
        } else if wal_copied {
            let _ = std::fs::remove_file(&dst_wal);
        }
    }
    // Migrate NSH `FileStorage` (`storage.json` + incremental append logs `storage.log` /
    // `storage.json.log`) even when `storage.json` does not yet exist and only `storage.log`
    // is present, as long as none of the destination storage files exist yet. When destination
    // storage already exists, merge missing `oarchat.pref.*` keys and union `emoji_memory`
    // records once so prior sandboxed emoji history & preferences are never lost.
    const STORAGE_FILES: [&str; 3] = ["storage.json", "storage.log", "storage.json.log"];
    let any_dst_storage_exists = STORAGE_FILES
        .iter()
        .any(|name| dst_dir.join(name).symlink_metadata().is_ok());
    if !any_dst_storage_exists {
        let mut copied_storage = 0usize;
        for name in STORAGE_FILES {
            if copy_regular_file_if_missing(&src_dir.join(name), &dst_dir.join(name)) {
                copied_storage += 1;
            }
        }
        migrated += copied_storage;
        if copied_storage > 0 {
            // Record a sidecar marker without rewriting the copied `storage.json`/`storage.log`
            // bytes so Launch 2 never re-merges `src_dir` and resurrects keys removed or skin
            // tones reset during Launch 1.
            write_sandbox_storage_migrated_sidecar(dst_dir);
        }
    } else {
        migrated += merge_sandbox_storage_prefs_if_needed(src_dir, dst_dir);
    }
    if copy_regular_file_if_missing(
        &src_dir.join("updates").join("oarchat-updater.json"),
        &dst_dir.join("updates").join("oarchat-updater.json"),
    ) {
        migrated += 1;
    }
    migrated
}

/// One-time, idempotent macOS upgrade bridge: earlier v1.0.1–v1.0.6 builds ran inside
/// macOS App Sandbox (`~/Library/Containers/com.omachat.omachatApp/Data/...`). When a
/// non-sandboxed Developer ID build launches for the first time, copy local SQLite state
/// and updater preferences into `~/Library/Application Support/com.omachat.omachatApp`
/// so drafts, cached history, and update preferences stay intact.
pub fn migrate_macos_sandbox_data_if_needed() {
    #[cfg(target_os = "macos")]
    {
        static DONE: OnceLock<()> = OnceLock::new();
        DONE.get_or_init(|| {
            if std::env::var_os("APP_SANDBOX_CONTAINER_ID").is_some()
                || non_empty_env("OARCHAT_DATA_DIR").is_some()
            {
                return;
            }
            let Ok(home) = std::env::var("HOME") else {
                return;
            };
            let id = Ids::MACOS_BUNDLE_ID;
            let sandbox_dir = PathBuf::from(format!(
                "{home}/Library/Containers/{id}/Data/Library/Application Support/{id}"
            ));
            let target_dir = PathBuf::from(format!("{home}/Library/Application Support/{id}"));
            let _ = migrate_sandbox_data_files(&sandbox_dir, &target_dir);
        });
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub fn legacy_drift_candidate_paths() -> Vec<PathBuf> {
    const DBS: &str = "oarchat_local.sqlite oarchat_local.db oarchat.sqlite oarchat_cache.sqlite app_database.sqlite";
    let mut dirs: Vec<PathBuf> = platform_app_data_dir().into_iter().collect();
    #[cfg(any(target_os = "macos", target_os = "linux", target_os = "ios"))]
    if let Ok(h) = std::env::var("HOME") {
        #[cfg(target_os = "macos")]
        {
            let (id, c) = (
                Ids::MACOS_BUNDLE_ID,
                format!("{h}/Library/Containers/{}/Data", Ids::MACOS_BUNDLE_ID),
            );
            dirs.push(format!("{h}/Documents").into());
            dirs.push(format!("{c}/Documents").into());
            dirs.push(format!("{c}/Library/Application Support/{id}").into());
        }
        #[cfg(target_os = "linux")]
        for sub in [Ids::MACOS_BUNDLE_ID, "oarchat_app"] {
            dirs.push(format!("{h}/.local/share/{sub}").into());
        }
        #[cfg(target_os = "ios")]
        dirs.push(format!("{h}/Documents").into());
    }
    #[cfg(target_os = "windows")]
    for v in ["APPDATA", "LOCALAPPDATA"] {
        if let Ok(b) = std::env::var(v) {
            dirs.push(PathBuf::from(b).join("com.omachat").join("omachat_app"));
        }
    }
    #[cfg(target_os = "android")]
    {
        if let Some(files_dir) = platform_app_data_dir()
            && let Some(app_root) = files_dir.parent()
        {
            for sub in ["app_flutter", "databases"] {
                dirs.push(app_root.join(sub));
            }
        }
        for sub in ["app_flutter", "databases"] {
            let p = PathBuf::from(format!(
                "/data/user/0/{}/{sub}",
                Ids::ANDROID_APPLICATION_ID
            ));
            if !dirs.contains(&p) {
                dirs.push(p);
            }
        }
    }
    dirs.into_iter()
        .flat_map(|d| DBS.split_whitespace().map(move |n| d.join(n)))
        .collect()
}

#[derive(Default)]
pub struct PlatformCredentialStore {
    state: Mutex<(bool, Option<StoredCredentials>)>,
}
static GLOBAL_CRED_STORE: OnceLock<PlatformCredentialStore> = OnceLock::new();
pub fn global_credential_store() -> &'static PlatformCredentialStore {
    GLOBAL_CRED_STORE.get_or_init(PlatformCredentialStore::new)
}
#[allow(dead_code)]
fn cred_err(e: impl std::fmt::Display) -> CoreError {
    CoreError::CredentialsUnavailable(e.to_string())
}

#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
impl PlatformCredentialStore {
    pub fn new() -> Self {
        Self::default()
    }
    fn os_keychain_enabled() -> bool {
        let enabled = !crate::is_in_memory_credential_test_mode();
        #[cfg(all(target_os = "macos", debug_assertions))]
        {
            enabled
                && std::env::var("OARCHAT_FORCE_OS_KEYCHAIN")
                    .is_ok_and(|v| matches!(v.trim(), "1" | "true" | "TRUE" | "yes" | "YES"))
        }
        #[cfg(target_os = "linux")]
        {
            enabled && linux_libsecret::is_available()
        }
        #[cfg(target_os = "android")]
        {
            enabled && android_keystore::is_available()
        }
        #[cfg(not(any(
            all(target_os = "macos", debug_assertions),
            target_os = "linux",
            target_os = "android"
        )))]
        {
            enabled
        }
    }
    fn normalize_legacy_api_base_url(raw: Option<&str>) -> String {
        let c = raw.map(|s| s.trim().trim_end_matches('/')).unwrap_or("");
        let legacy = "https://oarchat.com https://www.oarchat.com https://app.oarchat.com";
        if c.is_empty() || legacy.split_whitespace().any(|d| c.eq_ignore_ascii_case(d)) {
            "https://api.oarchat.com".into()
        } else {
            c.into()
        }
    }
    fn parse_legacy_session_json(raw: &str) -> Option<StoredCredentials> {
        let val: serde_json::Value = serde_json::from_str(raw).ok()?;
        let pick = |ks: &[&str]| ks.iter().find_map(|k| val.get(*k).and_then(|v| v.as_str()));
        let refresh_token =
            st!(pick(&["refresh_token", "refreshToken"]); filter(|s| !s.is_empty()))?.to_string();
        let api_base_url =
            Self::normalize_legacy_api_base_url(pick(&["api_base_url", "apiBaseUrl", "base_url"]));
        let user_id = pick(&["user_id", "userId"]).and_then(|s| uuid::Uuid::parse_str(s).ok());
        Some(StoredCredentials {
            refresh_token,
            api_base_url,
            user_id,
        })
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl PlatformCredentialStore {
    fn migrate_loaded<K: Copy>(
        v2: K,
        bundles: &[K],
        tokens: &[K],
        mut read: impl FnMut(K) -> CoreResult<Option<String>>,
    ) -> CoreResult<Option<StoredCredentials>> {
        if let Some(txt) = read(v2)?
            && let Ok(mut c) = serde_json::from_str::<StoredCredentials>(txt.trim())
        {
            let norm = Self::normalize_legacy_api_base_url(Some(&c.api_base_url));
            if norm != c.api_base_url {
                c.api_base_url = norm;
                let _ = Self::save_os_keychain(&c);
            }
            return Ok(Some(c));
        }
        for &k in bundles {
            if let Some(txt) = read(k)?
                && let Some(m) = Self::parse_legacy_session_json(txt.trim())
            {
                let _ = Self::save_os_keychain(&m);
                return Ok(Some(m));
            }
        }
        for &k in tokens {
            if let Some(rt) =
                st!(read(k)?; map(|s| s.trim().to_string()), filter(|s| !s.is_empty()))
            {
                let m = StoredCredentials {
                    refresh_token: rt,
                    api_base_url: "https://api.oarchat.com".into(),
                    user_id: None,
                };
                let _ = Self::save_os_keychain(&m);
                return Ok(Some(m));
            }
        }
        Ok(None)
    }
}

#[cfg(any(target_os = "macos", target_os = "ios"))]
impl PlatformCredentialStore {
    fn keychain_service() -> &'static str {
        [Ids::IOS_BUNDLE_ID, Ids::MACOS_BUNDLE_ID][cfg!(target_os = "macos") as usize]
    }
    fn keychain_services() -> [&'static str; 3] {
        let m = cfg!(target_os = "macos") as usize;
        [
            [Ids::IOS_BUNDLE_ID, Ids::MACOS_BUNDLE_ID][m],
            [Ids::MACOS_BUNDLE_ID, Ids::IOS_BUNDLE_ID][m],
            "oarchat",
        ]
    }
    fn is_keychain_access_denied(code: i32) -> bool {
        matches!(code, -128 | -25293 | -25308)
    }
    fn apple_read((svc, acct): (&str, &str)) -> CoreResult<Option<String>> {
        #[cfg(target_os = "ios")]
        {
            use security_framework::passwords::{PasswordOptions, generic_password};
            let mut opts = PasswordOptions::new_generic_password(svc, acct);
            opts.set_access_synchronized(Some(false));
            match generic_password(opts) {
                Ok(b) => return Ok(String::from_utf8(b).ok()),
                Err(e) if e.code() == -25300 => {}
                Err(e) => return Err(cred_err(e)),
            }
        }
        match security_framework::passwords::get_generic_password(svc, acct) {
            Ok(b) => Ok(String::from_utf8(b).ok()),
            Err(e) if e.code() == -25300 => Ok(None),
            Err(e) => Err(cred_err(e)),
        }
    }
    fn load_os_keychain() -> CoreResult<Option<StoredCredentials>> {
        let s = Self::keychain_services();
        let (b, t) = (s.map(|x| (x, ACCTS[1])), s.map(|x| (x, ACCTS[2])));
        Self::migrate_loaded(
            (Self::keychain_service(), ACCTS[0]),
            &b,
            &t,
            Self::apple_read,
        )
    }
    fn save_os_keychain(creds: &StoredCredentials) -> CoreResult<()> {
        let p = serde_json::to_vec(creds).map_err(|e| CoreError::Storage(e.to_string()))?;
        #[cfg(target_os = "ios")]
        {
            use core::ffi::c_void;
            use security_framework::passwords::{PasswordOptions, delete_generic_password_options};
            #[link(name = "CoreFoundation", kind = "framework")]
            unsafe extern "C" {
                static kCFBooleanFalse: *const c_void;
                static kCFTypeDictionaryKeyCallBacks: u8;
                static kCFTypeDictionaryValueCallBacks: u8;
                fn CFStringCreateWithBytes(
                    alloc: *const c_void,
                    bytes: *const u8,
                    num_bytes: isize,
                    encoding: u32,
                    is_external: u8,
                ) -> *const c_void;
                fn CFDataCreate(
                    alloc: *const c_void,
                    bytes: *const u8,
                    length: isize,
                ) -> *const c_void;
                fn CFDictionaryCreate(
                    alloc: *const c_void,
                    keys: *const *const c_void,
                    values: *const *const c_void,
                    num_values: isize,
                    key_callbacks: *const c_void,
                    value_callbacks: *const c_void,
                ) -> *const c_void;
                fn CFRelease(cf: *const c_void);
            }
            #[link(name = "Security", kind = "framework")]
            unsafe extern "C" {
                static kSecClass: *const c_void;
                static kSecClassGenericPassword: *const c_void;
                static kSecAttrService: *const c_void;
                static kSecAttrAccount: *const c_void;
                static kSecAttrSynchronizable: *const c_void;
                static kSecAttrAccessible: *const c_void;
                static kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly: *const c_void;
                static kSecValueData: *const c_void;
                fn SecItemUpdate(query: *const c_void, attrs: *const c_void) -> i32;
                fn SecItemAdd(attrs: *const c_void, result: *mut *const c_void) -> i32;
            }
            struct CfDrop(*const c_void);
            impl Drop for CfDrop {
                fn drop(&mut self) {
                    if !self.0.is_null() {
                        unsafe { CFRelease(self.0) };
                    }
                }
            }
            const K_CF_STRING_ENCODING_UTF8: u32 = 0x0800_0100;
            let service = Self::keychain_service();
            let acct = ACCTS[0];
            // Single-transaction atomic Keychain upsert:
            // 1. Try `SecItemUpdate(query={Class, Service, Account, Sync=false},
            //    update={ValueData, Accessible=AfterFirstUnlockThisDeviceOnly})` FIRST so
            //    routine 1h token refreshes NEVER delete-then-add (zero window of lost creds).
            // 2. Only when `errSecItemNotFound (-25300)` do we execute `SecItemAdd`.
            // 3. Only if an older entry carries an incompatible `kSecAttrAccessControl`
            //    (`errSecParam -50`) do we migrate it once by replacing it cleanly.
            let status: i32 = unsafe {
                let svc_cf = CFStringCreateWithBytes(
                    std::ptr::null(),
                    service.as_ptr(),
                    service.len() as isize,
                    K_CF_STRING_ENCODING_UTF8,
                    0,
                );
                let acct_cf = CFStringCreateWithBytes(
                    std::ptr::null(),
                    acct.as_ptr(),
                    acct.len() as isize,
                    K_CF_STRING_ENCODING_UTF8,
                    0,
                );
                let data_cf = CFDataCreate(std::ptr::null(), p.as_ptr(), p.len() as isize);
                let _g_svc = CfDrop(svc_cf);
                let _g_acct = CfDrop(acct_cf);
                let _g_data = CfDrop(data_cf);
                if svc_cf.is_null() || acct_cf.is_null() || data_cf.is_null() {
                    return Err(cred_err(
                        "CoreFoundation allocation failed for iOS Keychain",
                    ));
                }
                let kcb = (&raw const kCFTypeDictionaryKeyCallBacks).cast();
                let vcb = (&raw const kCFTypeDictionaryValueCallBacks).cast();

                let q_keys = [
                    kSecClass,
                    kSecAttrService,
                    kSecAttrAccount,
                    kSecAttrSynchronizable,
                ];
                let q_vals = [kSecClassGenericPassword, svc_cf, acct_cf, kCFBooleanFalse];
                let query = CFDictionaryCreate(
                    std::ptr::null(),
                    q_keys.as_ptr(),
                    q_vals.as_ptr(),
                    q_keys.len() as isize,
                    kcb,
                    vcb,
                );
                let u_keys = [kSecValueData, kSecAttrAccessible];
                let u_vals = [data_cf, kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly];
                let update = CFDictionaryCreate(
                    std::ptr::null(),
                    u_keys.as_ptr(),
                    u_vals.as_ptr(),
                    u_keys.len() as isize,
                    kcb,
                    vcb,
                );
                let a_keys = [
                    kSecClass,
                    kSecAttrService,
                    kSecAttrAccount,
                    kSecAttrSynchronizable,
                    kSecAttrAccessible,
                    kSecValueData,
                ];
                let a_vals = [
                    kSecClassGenericPassword,
                    svc_cf,
                    acct_cf,
                    kCFBooleanFalse,
                    kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly,
                    data_cf,
                ];
                let add = CFDictionaryCreate(
                    std::ptr::null(),
                    a_keys.as_ptr(),
                    a_vals.as_ptr(),
                    a_keys.len() as isize,
                    kcb,
                    vcb,
                );
                let _g_q = CfDrop(query);
                let _g_u = CfDrop(update);
                let _g_a = CfDrop(add);
                if query.is_null() || update.is_null() || add.is_null() {
                    return Err(cred_err("CFDictionaryCreate failed for iOS Keychain"));
                }
                let st = SecItemUpdate(query, update);
                if st == 0 {
                    0
                } else if st == -25300 {
                    // errSecItemNotFound -> add fresh entry (retry update once on -25299 race)
                    let add_st = SecItemAdd(add, std::ptr::null_mut());
                    if add_st == -25299 {
                        SecItemUpdate(query, update)
                    } else {
                        add_st
                    }
                } else if st == -50 {
                    // One-time migration off a legacy `kSecAttrAccessControl` entry
                    let mut del_opts = PasswordOptions::new_generic_password(service, acct);
                    del_opts.set_access_synchronized(Some(false));
                    let _ = delete_generic_password_options(del_opts);
                    let _ = security_framework::passwords::delete_generic_password(service, acct);
                    SecItemAdd(add, std::ptr::null_mut())
                } else {
                    st
                }
            };
            return if status == 0 {
                Ok(())
            } else {
                Err(cred_err(format!("iOS Keychain OSStatus({status})")))
            };
        }
        #[cfg(target_os = "macos")]
        {
            security_framework::passwords::set_generic_password(
                Self::keychain_service(),
                ACCTS[0],
                &p,
            )
            .map_err(cred_err)
        }
    }
    fn clear_os_keychain() -> CoreResult<()> {
        let (service, mut err_out) = (Self::keychain_service(), None);
        for svc in Self::keychain_services() {
            for acct in ACCTS {
                #[cfg(target_os = "ios")]
                {
                    use security_framework::passwords::{
                        PasswordOptions, delete_generic_password_options,
                    };
                    let mut opts = PasswordOptions::new_generic_password(svc, acct);
                    opts.set_access_synchronized(Some(false));
                    if let Err(e) = delete_generic_password_options(opts) {
                        if Self::is_keychain_access_denied(e.code()) {
                            return Err(cred_err(e));
                        }
                        if e.code() != -25300 && svc == service && acct == ACCTS[0] {
                            err_out = Some(cred_err(e));
                        }
                    }
                }
                if let Err(e) = security_framework::passwords::delete_generic_password(svc, acct) {
                    if Self::is_keychain_access_denied(e.code()) {
                        return Err(cred_err(e));
                    }
                    if e.code() != -25300 && svc == service && acct == ACCTS[0] {
                        err_out = Some(cred_err(e));
                    }
                }
            }
        }
        err_out.map_or(Ok(()), Err)
    }
}

#[cfg(target_os = "windows")]
const WIN_KEYS: [&str; 6] = [
    "OarChat:session.v2",
    "oarchat.session.bundle",
    "OarChat:oarchat.session.bundle",
    "com.omachat.omachatApp:oarchat.session.bundle",
    "oarchat.token",
    "OarChat:oarchat.token",
];

#[cfg(target_os = "windows")]
impl PlatformCredentialStore {
    fn read_windows_cred(name: &str) -> CoreResult<Option<String>> {
        use windows_sys::Win32::Foundation::{ERROR_NOT_FOUND, GetLastError};
        use windows_sys::Win32::Security::Credentials::{
            CRED_TYPE_GENERIC, CREDENTIALW, CredFree, CredReadW,
        };
        let target: Vec<u16> = name.encode_utf16().chain([0]).collect();
        let mut ptr: *mut CREDENTIALW = std::ptr::null_mut();
        if unsafe { CredReadW(target.as_ptr(), CRED_TYPE_GENERIC, 0, &mut ptr) } == 0
            || ptr.is_null()
        {
            let code = unsafe { GetLastError() };
            return if code == ERROR_NOT_FOUND {
                Ok(None)
            } else {
                Err(cred_err(format!("Windows CredReadW failed ({code})")))
            };
        }
        let bytes = unsafe {
            let c = &*ptr;
            if c.CredentialBlob.is_null() || c.CredentialBlobSize == 0 {
                Vec::new()
            } else {
                std::slice::from_raw_parts(c.CredentialBlob, c.CredentialBlobSize as usize).to_vec()
            }
        };
        unsafe { CredFree(ptr as *const core::ffi::c_void) };
        Ok(String::from_utf8(bytes).ok())
    }
    fn load_os_keychain() -> CoreResult<Option<StoredCredentials>> {
        Self::migrate_loaded(
            WIN_KEYS[0],
            &WIN_KEYS[1..4],
            &WIN_KEYS[4..],
            Self::read_windows_cred,
        )
    }
    fn save_os_keychain(creds: &StoredCredentials) -> CoreResult<()> {
        use windows_sys::Win32::Security::Credentials::{
            CRED_PERSIST_LOCAL_MACHINE, CRED_TYPE_GENERIC, CREDENTIALW, CredWriteW,
        };
        let mut target: Vec<u16> = "OarChat:session.v2\0".encode_utf16().collect();
        let mut user: Vec<u16> = "oarchat\0".encode_utf16().collect();
        let mut blob = serde_json::to_vec(creds).map_err(|e| CoreError::Storage(e.to_string()))?;
        let mut cred: CREDENTIALW = unsafe { core::mem::zeroed() };
        (cred.Type, cred.Persist) = (CRED_TYPE_GENERIC, CRED_PERSIST_LOCAL_MACHINE);
        (cred.TargetName, cred.UserName) = (target.as_mut_ptr(), user.as_mut_ptr());
        (cred.CredentialBlobSize, cred.CredentialBlob) = (blob.len() as u32, blob.as_mut_ptr());
        (unsafe { CredWriteW(&cred, 0) } != 0)
            .then_some(())
            .ok_or_else(|| cred_err("Windows CredWriteW failed"))
    }
    fn clear_os_keychain() -> CoreResult<()> {
        use windows_sys::Win32::Foundation::{ERROR_NOT_FOUND, GetLastError};
        use windows_sys::Win32::Security::Credentials::{CRED_TYPE_GENERIC, CredDeleteW};
        let mut err_out = None;
        for n in WIN_KEYS {
            let t: Vec<u16> = n.encode_utf16().chain([0]).collect();
            if unsafe { CredDeleteW(t.as_ptr(), CRED_TYPE_GENERIC, 0) } == 0 && n == WIN_KEYS[0] {
                let code = unsafe { GetLastError() };
                if code != ERROR_NOT_FOUND {
                    err_out = Some(cred_err(format!("Windows CredDeleteW failed ({code})")));
                }
            }
        }
        err_out.map_or(Ok(()), Err)
    }
}

#[cfg(target_os = "linux")]
mod linux_libsecret {
    use core::ffi::{CStr, c_char, c_int, c_uint, c_void};
    use std::ffi::CString;
    use std::ptr;
    use std::sync::OnceLock;

    const RTLD_LAZY: c_int = 1;
    const RTLD_LOCAL: c_int = 0;
    const SECRET_SCHEMA_DONT_MATCH_NAME: c_int = 1 << 1;
    const SECRET_SCHEMA_ATTRIBUTE_STRING: c_int = 0;

    #[repr(C)]
    struct GError {
        domain: c_uint,
        code: c_int,
        message: *mut c_char,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct SecretSchemaAttribute {
        name: *const c_char,
        attr_type: c_int,
    }

    #[repr(C)]
    struct SecretSchema {
        name: *const c_char,
        flags: c_int,
        attributes: [SecretSchemaAttribute; 32],
        reserved: c_int,
        reserved1: *mut c_void,
        reserved2: *mut c_void,
        reserved3: *mut c_void,
        reserved4: *mut c_void,
        reserved5: *mut c_void,
        reserved6: *mut c_void,
        reserved7: *mut c_void,
    }

    // SAFETY: `SecretSchema` holds only static NUL-terminated C strings and null pointers.
    unsafe impl Sync for SecretSchema {}

    static SCHEMA: SecretSchema = {
        let mut attrs = [SecretSchemaAttribute {
            name: ptr::null(),
            attr_type: 0,
        }; 32];
        attrs[0] = SecretSchemaAttribute {
            name: c"application".as_ptr(),
            attr_type: SECRET_SCHEMA_ATTRIBUTE_STRING,
        };
        attrs[1] = SecretSchemaAttribute {
            name: c"key".as_ptr(),
            attr_type: SECRET_SCHEMA_ATTRIBUTE_STRING,
        };
        SecretSchema {
            name: c"org.freedesktop.Secret.Generic".as_ptr(),
            flags: SECRET_SCHEMA_DONT_MATCH_NAME,
            attributes: attrs,
            reserved: 0,
            reserved1: ptr::null_mut(),
            reserved2: ptr::null_mut(),
            reserved3: ptr::null_mut(),
            reserved4: ptr::null_mut(),
            reserved5: ptr::null_mut(),
            reserved6: ptr::null_mut(),
            reserved7: ptr::null_mut(),
        }
    };

    unsafe extern "C" {
        fn dlopen(filename: *const c_char, flag: c_int) -> *mut c_void;
        fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
    }

    type LookupSyncFn = unsafe extern "C" fn(
        *const SecretSchema,
        *mut c_void,
        *mut *mut GError,
        ...
    ) -> *mut c_char;
    type StoreSyncFn = unsafe extern "C" fn(
        *const SecretSchema,
        *const c_char,
        *const c_char,
        *const c_char,
        *mut c_void,
        *mut *mut GError,
        ...
    ) -> c_int;
    type ClearSyncFn =
        unsafe extern "C" fn(*const SecretSchema, *mut c_void, *mut *mut GError, ...) -> c_int;
    type FreePasswordFn = unsafe extern "C" fn(*mut c_char);
    type FreeGErrorFn = unsafe extern "C" fn(*mut GError);

    struct LibSecretApi {
        lookup_sync: LookupSyncFn,
        store_sync: StoreSyncFn,
        clear_sync: ClearSyncFn,
        free_password: FreePasswordFn,
        free_gerror: FreeGErrorFn,
    }

    // SAFETY: Function pointers loaded from `libsecret-1.so.0` are process-global and immutable.
    unsafe impl Send for LibSecretApi {}
    unsafe impl Sync for LibSecretApi {}

    fn api() -> Option<&'static LibSecretApi> {
        static API: OnceLock<Option<LibSecretApi>> = OnceLock::new();
        API.get_or_init(|| {
            // SAFETY: Loading the standard system `libsecret-1.so.0` shared object and resolving
            // its documented C ABI entry points.
            unsafe {
                let handle = dlopen(c"libsecret-1.so.0".as_ptr(), RTLD_LAZY | RTLD_LOCAL);
                if handle.is_null() {
                    return None;
                }
                let lookup = dlsym(handle, c"secret_password_lookup_sync".as_ptr());
                let store = dlsym(handle, c"secret_password_store_sync".as_ptr());
                let clear = dlsym(handle, c"secret_password_clear_sync".as_ptr());
                let free_pw = dlsym(handle, c"secret_password_free".as_ptr());
                let free_err = dlsym(handle, c"g_error_free".as_ptr());
                if lookup.is_null()
                    || store.is_null()
                    || clear.is_null()
                    || free_pw.is_null()
                    || free_err.is_null()
                {
                    return None;
                }
                Some(LibSecretApi {
                    lookup_sync: core::mem::transmute::<*mut c_void, LookupSyncFn>(lookup),
                    store_sync: core::mem::transmute::<*mut c_void, StoreSyncFn>(store),
                    clear_sync: core::mem::transmute::<*mut c_void, ClearSyncFn>(clear),
                    free_password: core::mem::transmute::<*mut c_void, FreePasswordFn>(free_pw),
                    free_gerror: core::mem::transmute::<*mut c_void, FreeGErrorFn>(free_err),
                })
            }
        })
        .as_ref()
    }

    pub(super) fn is_available() -> bool {
        std::env::var_os("DBUS_SESSION_BUS_ADDRESS").is_some() && api().is_some()
    }

    fn take_gerror(api: &LibSecretApi, err: *mut GError) -> String {
        // SAFETY: `err` is a non-null `GError*` returned by libsecret and freed via `g_error_free`.
        unsafe {
            let msg = if !(*err).message.is_null() {
                CStr::from_ptr((*err).message)
                    .to_string_lossy()
                    .into_owned()
            } else {
                format!("libsecret error code {}", (*err).code)
            };
            (api.free_gerror)(err);
            msg
        }
    }

    pub(super) fn lookup(key: &str) -> Result<Option<String>, String> {
        let api = api().ok_or_else(|| "libsecret-1.so.0 unavailable".to_string())?;
        let key_c = CString::new(key).map_err(|e| e.to_string())?;
        let mut err: *mut GError = ptr::null_mut();
        // SAFETY: Passing static schema and valid NUL-terminated key/value pairs terminated by NULL.
        let pw = unsafe {
            (api.lookup_sync)(
                &SCHEMA,
                ptr::null_mut(),
                &mut err,
                c"application".as_ptr(),
                c"oarchat".as_ptr(),
                c"key".as_ptr(),
                key_c.as_ptr(),
                ptr::null::<c_char>(),
            )
        };
        if !err.is_null() {
            return Err(take_gerror(api, err));
        }
        if pw.is_null() {
            return Ok(None);
        }
        // SAFETY: `pw` is a valid NUL-terminated UTF-8 secret allocated by libsecret.
        let out = unsafe { CStr::from_ptr(pw).to_string_lossy().into_owned() };
        unsafe { (api.free_password)(pw) };
        Ok(Some(out))
    }

    pub(super) fn store(key: &str, secret: &str) -> Result<(), String> {
        let api = api().ok_or_else(|| "libsecret-1.so.0 unavailable".to_string())?;
        let key_c = CString::new(key).map_err(|e| e.to_string())?;
        let sec_c = CString::new(secret).map_err(|e| e.to_string())?;
        let mut err: *mut GError = ptr::null_mut();
        // SAFETY: Passing static schema, default collection, label, secret, and NULL-terminated attrs.
        let ok = unsafe {
            (api.store_sync)(
                &SCHEMA,
                c"default".as_ptr(),
                c"OarChat Session".as_ptr(),
                sec_c.as_ptr(),
                ptr::null_mut(),
                &mut err,
                c"application".as_ptr(),
                c"oarchat".as_ptr(),
                c"key".as_ptr(),
                key_c.as_ptr(),
                ptr::null::<c_char>(),
            )
        };
        if !err.is_null() {
            return Err(take_gerror(api, err));
        }
        if ok == 0 {
            return Err("libsecret_password_store_sync returned false".into());
        }
        Ok(())
    }

    pub(super) fn clear(key: &str) -> Result<(), String> {
        let api = api().ok_or_else(|| "libsecret-1.so.0 unavailable".to_string())?;
        let key_c = CString::new(key).map_err(|e| e.to_string())?;
        let mut err: *mut GError = ptr::null_mut();
        // SAFETY: Passing static schema and NULL-terminated attribute pairs.
        let _ = unsafe {
            (api.clear_sync)(
                &SCHEMA,
                ptr::null_mut(),
                &mut err,
                c"application".as_ptr(),
                c"oarchat".as_ptr(),
                c"key".as_ptr(),
                key_c.as_ptr(),
                ptr::null::<c_char>(),
            )
        };
        if !err.is_null() {
            return Err(take_gerror(api, err));
        }
        Ok(())
    }
}

#[cfg(target_os = "linux")]
impl PlatformCredentialStore {
    fn load_os_keychain() -> CoreResult<Option<StoredCredentials>> {
        Self::migrate_loaded(ACCTS[0], &[ACCTS[1]], &[ACCTS[2]], |k| {
            linux_libsecret::lookup(k).map_err(cred_err)
        })
    }
    fn save_os_keychain(creds: &StoredCredentials) -> CoreResult<()> {
        let p = serde_json::to_string(creds).map_err(|e| CoreError::Storage(e.to_string()))?;
        linux_libsecret::store(ACCTS[0], &p).map_err(cred_err)
    }
    fn clear_os_keychain() -> CoreResult<()> {
        let mut err_out = None;
        for k in ACCTS {
            let res = linux_libsecret::clear(k);
            if k == ACCTS[0]
                && let Err(e) = res
            {
                err_out = Some(cred_err(e));
            }
        }
        err_out.map_or(Ok(()), Err)
    }
}

#[cfg(target_os = "android")]
mod android_keystore {
    use super::Ids;
    use jni::JNIEnv;
    use jni::objects::{JByteArray, JObject, JString, JValue};
    use std::mem::ManuallyDrop;
    use std::path::PathBuf;

    const PREFS_NAME: &str = "oarchat_secure_session";
    const LEGACY_FLUTTER_PREFS_NAME: &str = "FlutterSecureStorage";
    const LEGACY_FLUTTER_KEY_PREFIX: &str =
        "VGhpcyBpcyB0aGUgcHJlZml4IGZvciBhIHNlY3VyZSBzdG9yYWdlCg";
    const LEGACY_FLUTTER_AES_KEY_PREF: &str =
        "VGhpcyBpcyB0aGUga2V5IGZvciBhIHNlY3VyZSBzdG9yYWdlIEFFUyBLZXkK";
    const LEGACY_FLUTTER_RSA_ALIASES: [&str; 2] = [
        "flutter_secure_storage_service",
        "com.omachat.omachat_app.FlutterSecureStoragePluginKey",
    ];
    const CIPHER_PREFIX: &str = "v1:";
    const AES_GCM_IV_LEN: usize = 12;
    const AES_CBC_IV_LEN: usize = 16;

    fn encode_b64(input: &[u8]) -> String {
        const B: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
        for c in input.chunks(3) {
            let (b0, b1, b2) = (c[0], *c.get(1).unwrap_or(&0), *c.get(2).unwrap_or(&0));
            out.push(B[(b0 >> 2) as usize] as char);
            out.push(B[(((b0 & 3) << 4) | (b1 >> 4)) as usize] as char);
            out.push(if c.len() > 1 {
                B[(((b1 & 15) << 2) | (b2 >> 6)) as usize] as char
            } else {
                '='
            });
            out.push(if c.len() > 2 {
                B[(b2 & 63) as usize] as char
            } else {
                '='
            });
        }
        out
    }

    fn decode_b64(input: &str) -> Option<Vec<u8>> {
        let val = |b: u8| -> Option<u8> {
            match b {
                b'A'..=b'Z' => Some(b - b'A'),
                b'a'..=b'z' => Some(b - b'a' + 26),
                b'0'..=b'9' => Some(b - b'0' + 52),
                b'+' => Some(62),
                b'/' => Some(63),
                _ => None,
            }
        };
        let bytes: Vec<u8> = input.bytes().filter(|b| !b.is_ascii_whitespace()).collect();
        if bytes.len() % 4 != 0 {
            return None;
        }
        let mut out = Vec::with_capacity(bytes.len() / 4 * 3);
        for chunk in bytes.chunks_exact(4) {
            let (a, b) = (val(chunk[0])?, val(chunk[1])?);
            out.push((a << 2) | (b >> 4));
            if chunk[2] != b'=' {
                let c = val(chunk[2])?;
                out.push((b << 4) | (c >> 2));
                if chunk[3] != b'=' {
                    let d = val(chunk[3])?;
                    out.push((c << 6) | d);
                }
            }
        }
        Some(out)
    }

    pub(super) fn is_available() -> bool {
        let ctx = ndk_context::android_context();
        !ctx.vm().is_null() && !ctx.context().is_null()
    }

    fn with_android_ctx<T>(
        f: impl for<'local> FnOnce(&mut JNIEnv<'local>, &JObject<'local>) -> Result<T, String>,
    ) -> Result<T, String> {
        let ctx = ndk_context::android_context();
        if ctx.vm().is_null() || ctx.context().is_null() {
            return Err("Android ndk_context is not initialized".into());
        }
        // SAFETY: `nsh-platform-android` initializes `ndk_context` with a valid JavaVM and
        // global Application Context reference before running any Rust extension code.
        let vm = unsafe { jni::JavaVM::from_raw(ctx.vm().cast()) }
            .map_err(|e| format!("JavaVM::from_raw failed: {e}"))?;
        let mut env = vm
            .attach_current_thread()
            .map_err(|e| format!("JNI attach_current_thread failed: {e}"))?;
        let res = env
            .with_local_frame(64, |env| -> jni::errors::Result<Result<T, String>> {
                // Wrap global context ref in ManuallyDrop so dropping never deletes the host's global ref.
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

    pub(super) fn app_files_dir() -> Option<PathBuf> {
        with_android_ctx(|env, app_ctx| {
            let file_obj = env
                .call_method(app_ctx, "getFilesDir", "()Ljava/io/File;", &[])
                .map_err(|e| e.to_string())?
                .l()
                .map_err(|e| e.to_string())?;
            if file_obj.is_null() {
                return Err("getFilesDir returned null".into());
            }
            let path_obj = env
                .call_method(&file_obj, "getAbsolutePath", "()Ljava/lang/String;", &[])
                .map_err(|e| e.to_string())?
                .l()
                .map_err(|e| e.to_string())?;
            let path_str: String = env
                .get_string(&JString::from(path_obj))
                .map_err(|e| e.to_string())?
                .into();
            Ok(PathBuf::from(path_str))
        })
        .ok()
    }

    /// Looks up the existing AES-256-GCM key in `AndroidKeyStore` WITHOUT generating a
    /// replacement key on read, so a transient `keystore2` hiccup after APK replacement
    /// never overwrites the existing key alias with a fresh random key.
    fn get_existing_secret_key<'a>(env: &mut JNIEnv<'a>) -> Result<Option<JObject<'a>>, String> {
        let ks_type = env
            .new_string("AndroidKeyStore")
            .map_err(|e| e.to_string())?;
        let ks = env
            .call_static_method(
                "java/security/KeyStore",
                "getInstance",
                "(Ljava/lang/String;)Ljava/security/KeyStore;",
                &[JValue::Object(&ks_type)],
            )
            .map_err(|e| e.to_string())?
            .l()
            .map_err(|e| e.to_string())?;
        env.call_method(
            &ks,
            "load",
            "(Ljava/security/KeyStore$LoadStoreParameter;)V",
            &[JValue::Object(&JObject::null())],
        )
        .map_err(|e| e.to_string())?;

        let alias_j = env
            .new_string(Ids::ANDROID_KEYSTORE_ALIAS)
            .map_err(|e| e.to_string())?;
        let exists = env
            .call_method(
                &ks,
                "containsAlias",
                "(Ljava/lang/String;)Z",
                &[JValue::Object(&alias_j)],
            )
            .map_err(|e| e.to_string())?
            .z()
            .map_err(|e| e.to_string())?;
        if !exists {
            return Ok(None);
        }
        let key = env
            .call_method(
                &ks,
                "getKey",
                "(Ljava/lang/String;[C)Ljava/security/Key;",
                &[JValue::Object(&alias_j), JValue::Object(&JObject::null())],
            )
            .map_err(|e| e.to_string())?
            .l()
            .map_err(|e| e.to_string())?;
        if key.is_null() {
            Ok(None)
        } else {
            Ok(Some(key))
        }
    }

    fn get_or_create_secret_key<'a>(env: &mut JNIEnv<'a>) -> Result<JObject<'a>, String> {
        if let Some(key) = get_existing_secret_key(env)? {
            return Ok(key);
        }
        let ks_type = env
            .new_string("AndroidKeyStore")
            .map_err(|e| e.to_string())?;
        let alias_j = env
            .new_string(Ids::ANDROID_KEYSTORE_ALIAS)
            .map_err(|e| e.to_string())?;

        // Generate a hardware-backed AES-256-GCM key inside AndroidKeyStore (minSdk >= 26).
        let alg = env.new_string("AES").map_err(|e| e.to_string())?;
        let kg = env
            .call_static_method(
                "javax/crypto/KeyGenerator",
                "getInstance",
                "(Ljava/lang/String;Ljava/lang/String;)Ljavax/crypto/KeyGenerator;",
                &[JValue::Object(&alg), JValue::Object(&ks_type)],
            )
            .map_err(|e| e.to_string())?
            .l()
            .map_err(|e| e.to_string())?;

        // PURPOSE_ENCRYPT (1) | PURPOSE_DECRYPT (2) = 3
        let builder = env
            .new_object(
                "android/security/keystore/KeyGenParameterSpec$Builder",
                "(Ljava/lang/String;I)V",
                &[JValue::Object(&alias_j), JValue::Int(3)],
            )
            .map_err(|e| e.to_string())?;
        let gcm_str = env.new_string("GCM").map_err(|e| e.to_string())?;
        let block_modes = env
            .new_object_array(1, "java/lang/String", &gcm_str)
            .map_err(|e| e.to_string())?;
        let nopad_str = env.new_string("NoPadding").map_err(|e| e.to_string())?;
        let paddings = env
            .new_object_array(1, "java/lang/String", &nopad_str)
            .map_err(|e| e.to_string())?;

        let b1 = env
            .call_method(
                &builder,
                "setBlockModes",
                "([Ljava/lang/String;)Landroid/security/keystore/KeyGenParameterSpec$Builder;",
                &[JValue::Object(&block_modes)],
            )
            .map_err(|e| e.to_string())?
            .l()
            .map_err(|e| e.to_string())?;
        let b2 = env
            .call_method(
                &b1,
                "setEncryptionPaddings",
                "([Ljava/lang/String;)Landroid/security/keystore/KeyGenParameterSpec$Builder;",
                &[JValue::Object(&paddings)],
            )
            .map_err(|e| e.to_string())?
            .l()
            .map_err(|e| e.to_string())?;
        let b3 = env
            .call_method(
                &b2,
                "setKeySize",
                "(I)Landroid/security/keystore/KeyGenParameterSpec$Builder;",
                &[JValue::Int(256)],
            )
            .map_err(|e| e.to_string())?
            .l()
            .map_err(|e| e.to_string())?;
        let spec = env
            .call_method(
                &b3,
                "build",
                "()Landroid/security/keystore/KeyGenParameterSpec;",
                &[],
            )
            .map_err(|e| e.to_string())?
            .l()
            .map_err(|e| e.to_string())?;

        env.call_method(
            &kg,
            "init",
            "(Ljava/security/spec/AlgorithmParameterSpec;)V",
            &[JValue::Object(&spec)],
        )
        .map_err(|e| e.to_string())?;
        env.call_method(&kg, "generateKey", "()Ljavax/crypto/SecretKey;", &[])
            .map_err(|e| e.to_string())?
            .l()
            .map_err(|e| e.to_string())
    }

    fn encrypt_value(env: &mut JNIEnv<'_>, plaintext: &[u8]) -> Result<String, String> {
        let key = get_or_create_secret_key(env)?;
        let xform = env
            .new_string("AES/GCM/NoPadding")
            .map_err(|e| e.to_string())?;
        let cipher = env
            .call_static_method(
                "javax/crypto/Cipher",
                "getInstance",
                "(Ljava/lang/String;)Ljavax/crypto/Cipher;",
                &[JValue::Object(&xform)],
            )
            .map_err(|e| e.to_string())?
            .l()
            .map_err(|e| e.to_string())?;
        // Cipher.ENCRYPT_MODE = 1
        env.call_method(
            &cipher,
            "init",
            "(ILjava/security/Key;)V",
            &[JValue::Int(1), JValue::Object(&key)],
        )
        .map_err(|e| e.to_string())?;
        let pt_arr = env
            .byte_array_from_slice(plaintext)
            .map_err(|e| e.to_string())?;
        let ct_obj = env
            .call_method(&cipher, "doFinal", "([B)[B", &[JValue::Object(&pt_arr)])
            .map_err(|e| e.to_string())?
            .l()
            .map_err(|e| e.to_string())?;
        let iv_obj = env
            .call_method(&cipher, "getIV", "()[B", &[])
            .map_err(|e| e.to_string())?
            .l()
            .map_err(|e| e.to_string())?;
        let iv = env
            .convert_byte_array(JByteArray::from(iv_obj))
            .map_err(|e| e.to_string())?;
        let ct = env
            .convert_byte_array(JByteArray::from(ct_obj))
            .map_err(|e| e.to_string())?;
        if iv.len() != AES_GCM_IV_LEN {
            return Err(format!(
                "unexpected AndroidKeyStore GCM IV length {}",
                iv.len()
            ));
        }
        let mut combined = Vec::with_capacity(iv.len() + ct.len());
        combined.extend_from_slice(&iv);
        combined.extend_from_slice(&ct);
        Ok(format!("{CIPHER_PREFIX}{}", encode_b64(&combined)))
    }

    fn decrypt_value(env: &mut JNIEnv<'_>, encoded: &str) -> Result<Option<String>, String> {
        let Some(b64) = encoded.strip_prefix(CIPHER_PREFIX) else {
            return Ok(None);
        };
        let Some(raw) = decode_b64(b64) else {
            return Ok(None);
        };
        if raw.len() <= AES_GCM_IV_LEN + 16 {
            return Ok(None);
        }
        let (iv, ct) = raw.split_at(AES_GCM_IV_LEN);
        let Some(key) = get_existing_secret_key(env)? else {
            return Err("AndroidKeyStore secret key alias missing".into());
        };
        let xform = env
            .new_string("AES/GCM/NoPadding")
            .map_err(|e| e.to_string())?;
        let cipher = env
            .call_static_method(
                "javax/crypto/Cipher",
                "getInstance",
                "(Ljava/lang/String;)Ljavax/crypto/Cipher;",
                &[JValue::Object(&xform)],
            )
            .map_err(|e| e.to_string())?
            .l()
            .map_err(|e| e.to_string())?;
        let iv_arr = env.byte_array_from_slice(iv).map_err(|e| e.to_string())?;
        let gcm_spec = env
            .new_object(
                "javax/crypto/spec/GCMParameterSpec",
                "(I[B)V",
                &[JValue::Int(128), JValue::Object(&iv_arr)],
            )
            .map_err(|e| e.to_string())?;
        // Cipher.DECRYPT_MODE = 2
        env.call_method(
            &cipher,
            "init",
            "(ILjava/security/Key;Ljava/security/spec/AlgorithmParameterSpec;)V",
            &[
                JValue::Int(2),
                JValue::Object(&key),
                JValue::Object(&gcm_spec),
            ],
        )
        .map_err(|e| e.to_string())?;
        let ct_arr = env.byte_array_from_slice(ct).map_err(|e| e.to_string())?;
        let pt_obj = env
            .call_method(&cipher, "doFinal", "([B)[B", &[JValue::Object(&ct_arr)])
            .map_err(|e| e.to_string())?
            .l()
            .map_err(|e| e.to_string())?;
        let pt = env
            .convert_byte_array(JByteArray::from(pt_obj))
            .map_err(|e| e.to_string())?;
        Ok(String::from_utf8(pt).ok())
    }

    fn open_named_prefs<'a>(
        env: &mut JNIEnv<'a>,
        app_ctx: &JObject<'_>,
        prefs_name: &str,
    ) -> Result<JObject<'a>, String> {
        let name = env.new_string(prefs_name).map_err(|e| e.to_string())?;
        env.call_method(
            app_ctx,
            "getSharedPreferences",
            "(Ljava/lang/String;I)Landroid/content/SharedPreferences;",
            &[JValue::Object(&name), JValue::Int(0)],
        )
        .map_err(|e| e.to_string())?
        .l()
        .map_err(|e| e.to_string())
    }

    fn open_prefs<'a>(env: &mut JNIEnv<'a>, app_ctx: &JObject<'_>) -> Result<JObject<'a>, String> {
        open_named_prefs(env, app_ctx, PREFS_NAME)
    }

    fn prefs_get_string(
        env: &mut JNIEnv<'_>,
        prefs: &JObject<'_>,
        key: &str,
    ) -> Result<Option<String>, String> {
        let k = env.new_string(key).map_err(|e| e.to_string())?;
        let val = env
            .call_method(
                prefs,
                "getString",
                "(Ljava/lang/String;Ljava/lang/String;)Ljava/lang/String;",
                &[JValue::Object(&k), JValue::Object(&JObject::null())],
            )
            .map_err(|e| e.to_string())?
            .l()
            .map_err(|e| e.to_string())?;
        if val.is_null() {
            return Ok(None);
        }
        let raw: String = env
            .get_string(&JString::from(val))
            .map_err(|e| e.to_string())?
            .into();
        Ok(Some(raw))
    }

    fn legacy_flutter_pref_key(key: &str) -> String {
        format!("{LEGACY_FLUTTER_KEY_PREFIX}_{key}")
    }

    /// Best-effort read of legacy Flutter `flutter_secure_storage` Android entries
    /// (`FlutterSecureStorage` SharedPreferences with AndroidKeyStore RSA-wrapped AES key,
    /// supporting both AES/GCM/NoPadding and AES/CBC/PKCS7Padding) so users upgrading
    /// from the legacy Flutter Android client retain their session and Drift migration owner.
    fn read_legacy_flutter_entry(
        env: &mut JNIEnv<'_>,
        app_ctx: &JObject<'_>,
        key: &str,
    ) -> Option<String> {
        let prefs = open_named_prefs(env, app_ctx, LEGACY_FLUTTER_PREFS_NAME).ok()?;
        let pref_key = legacy_flutter_pref_key(key);
        let encoded_val = prefs_get_string(env, &prefs, &pref_key).ok().flatten()?;
        let wrapped_key_b64 = prefs_get_string(env, &prefs, LEGACY_FLUTTER_AES_KEY_PREF)
            .ok()
            .flatten()?;
        let wrapped_key_bytes = decode_b64(&wrapped_key_b64)?;
        let raw_val = decode_b64(&encoded_val)?;

        let ks_type = env.new_string("AndroidKeyStore").ok()?;
        let ks = env
            .call_static_method(
                "java/security/KeyStore",
                "getInstance",
                "(Ljava/lang/String;)Ljava/security/KeyStore;",
                &[JValue::Object(&ks_type)],
            )
            .ok()?
            .l()
            .ok()?;
        env.call_method(
            &ks,
            "load",
            "(Ljava/security/KeyStore$LoadStoreParameter;)V",
            &[JValue::Object(&JObject::null())],
        )
        .ok()?;

        let mut private_key = None;
        for alias in LEGACY_FLUTTER_RSA_ALIASES {
            let alias_j = env.new_string(alias).ok()?;
            let k = env
                .call_method(
                    &ks,
                    "getKey",
                    "(Ljava/lang/String;[C)Ljava/security/Key;",
                    &[JValue::Object(&alias_j), JValue::Object(&JObject::null())],
                )
                .ok()
                .and_then(|v| v.l().ok());
            if env.exception_check().unwrap_or(false) {
                let _ = env.exception_clear();
                continue;
            }
            if let Some(obj) = k
                && !obj.is_null()
            {
                private_key = Some(obj);
                break;
            }
        }
        let rsa_key = private_key?;

        let mut aes_key_obj = None;
        let aes_alg = env.new_string("AES").ok()?;
        let wrapped_arr = env.byte_array_from_slice(&wrapped_key_bytes).ok()?;
        for rsa_xform in [
            "RSA/ECB/PKCS1Padding",
            "RSA/ECB/OAEPWithSHA-256AndMGF1Padding",
        ] {
            let xf = env.new_string(rsa_xform).ok()?;
            let cipher = match env
                .call_static_method(
                    "javax/crypto/Cipher",
                    "getInstance",
                    "(Ljava/lang/String;)Ljavax/crypto/Cipher;",
                    &[JValue::Object(&xf)],
                )
                .and_then(|v| v.l())
            {
                Ok(c) => c,
                Err(_) => {
                    let _ = env.exception_clear();
                    continue;
                }
            };
            // Cipher.UNWRAP_MODE = 4, Cipher.SECRET_KEY = 3
            let unwrapped = env
                .call_method(
                    &cipher,
                    "init",
                    "(ILjava/security/Key;)V",
                    &[JValue::Int(4), JValue::Object(&rsa_key)],
                )
                .and_then(|_| {
                    env.call_method(
                        &cipher,
                        "unwrap",
                        "([BLjava/lang/String;I)Ljava/security/Key;",
                        &[
                            JValue::Object(&wrapped_arr),
                            JValue::Object(&aes_alg),
                            JValue::Int(3),
                        ],
                    )
                })
                .and_then(|v| v.l());
            if env.exception_check().unwrap_or(false) {
                let _ = env.exception_clear();
                continue;
            }
            if let Ok(k) = unwrapped
                && !k.is_null()
            {
                aes_key_obj = Some(k);
                break;
            }
        }
        let aes_key = aes_key_obj?;

        // Try AES/GCM/NoPadding (12-byte IV) first, then legacy AES/CBC/PKCS7Padding (16-byte IV).
        if raw_val.len() > AES_GCM_IV_LEN + 16 {
            let (iv, ct) = raw_val.split_at(AES_GCM_IV_LEN);
            if let (Ok(xf), Ok(iv_arr), Ok(ct_arr)) = (
                env.new_string("AES/GCM/NoPadding"),
                env.byte_array_from_slice(iv),
                env.byte_array_from_slice(ct),
            ) && let Ok(cipher) = env
                .call_static_method(
                    "javax/crypto/Cipher",
                    "getInstance",
                    "(Ljava/lang/String;)Ljavax/crypto/Cipher;",
                    &[JValue::Object(&xf)],
                )
                .and_then(|v| v.l())
                && let Ok(spec) = env.new_object(
                    "javax/crypto/spec/GCMParameterSpec",
                    "(I[B)V",
                    &[JValue::Int(128), JValue::Object(&iv_arr)],
                )
                && env
                    .call_method(
                        &cipher,
                        "init",
                        "(ILjava/security/Key;Ljava/security/spec/AlgorithmParameterSpec;)V",
                        &[
                            JValue::Int(2),
                            JValue::Object(&aes_key),
                            JValue::Object(&spec),
                        ],
                    )
                    .is_ok()
                && let Ok(pt_obj) = env
                    .call_method(&cipher, "doFinal", "([B)[B", &[JValue::Object(&ct_arr)])
                    .and_then(|v| v.l())
                && !env.exception_check().unwrap_or(false)
                && let Ok(pt) = env.convert_byte_array(JByteArray::from(pt_obj))
                && let Ok(s) = String::from_utf8(pt)
            {
                return Some(s);
            }
            if env.exception_check().unwrap_or(false) {
                let _ = env.exception_clear();
            }
        }
        if raw_val.len() > AES_CBC_IV_LEN {
            let (iv, ct) = raw_val.split_at(AES_CBC_IV_LEN);
            if let (Ok(xf), Ok(iv_arr), Ok(ct_arr)) = (
                env.new_string("AES/CBC/PKCS7Padding"),
                env.byte_array_from_slice(iv),
                env.byte_array_from_slice(ct),
            ) && let Ok(cipher) = env
                .call_static_method(
                    "javax/crypto/Cipher",
                    "getInstance",
                    "(Ljava/lang/String;)Ljavax/crypto/Cipher;",
                    &[JValue::Object(&xf)],
                )
                .and_then(|v| v.l())
                && let Ok(spec) = env.new_object(
                    "javax/crypto/spec/IvParameterSpec",
                    "([B)V",
                    &[JValue::Object(&iv_arr)],
                )
                && env
                    .call_method(
                        &cipher,
                        "init",
                        "(ILjava/security/Key;Ljava/security/spec/AlgorithmParameterSpec;)V",
                        &[
                            JValue::Int(2),
                            JValue::Object(&aes_key),
                            JValue::Object(&spec),
                        ],
                    )
                    .is_ok()
                && let Ok(pt_obj) = env
                    .call_method(&cipher, "doFinal", "([B)[B", &[JValue::Object(&ct_arr)])
                    .and_then(|v| v.l())
                && !env.exception_check().unwrap_or(false)
                && let Ok(pt) = env.convert_byte_array(JByteArray::from(pt_obj))
                && let Ok(s) = String::from_utf8(pt)
            {
                return Some(s);
            }
            if env.exception_check().unwrap_or(false) {
                let _ = env.exception_clear();
            }
        }
        None
    }

    fn retry_keystore_op<T>(mut op: impl FnMut() -> Result<T, String>) -> Result<T, String> {
        const DELAYS_MS: [u64; 2] = [50, 150];
        let mut last_err = match op() {
            Ok(v) => return Ok(v),
            Err(e) => e,
        };
        for delay in DELAYS_MS {
            std::thread::sleep(std::time::Duration::from_millis(delay));
            match op() {
                Ok(v) => return Ok(v),
                Err(e) => last_err = e,
            }
        }
        Err(last_err)
    }

    pub(super) fn read(key: &str) -> Result<Option<String>, String> {
        retry_keystore_op(|| {
            with_android_ctx(|env, app_ctx| {
                let prefs = open_prefs(env, app_ctx)?;
                if let Some(raw) = prefs_get_string(env, &prefs, key)?
                    && let Some(dec) = decrypt_value(env, &raw)?
                {
                    return Ok(Some(dec));
                }
                if let Some(legacy) = read_legacy_flutter_entry(env, app_ctx, key) {
                    return Ok(Some(legacy));
                }
                Ok(None)
            })
        })
    }

    pub(super) fn write(key: &str, plaintext: &str) -> Result<(), String> {
        retry_keystore_op(|| {
            with_android_ctx(|env, app_ctx| {
                let encrypted = encrypt_value(env, plaintext.as_bytes())?;
                let prefs = open_prefs(env, app_ctx)?;
                let editor = env
                    .call_method(
                        &prefs,
                        "edit",
                        "()Landroid/content/SharedPreferences$Editor;",
                        &[],
                    )
                    .map_err(|e| e.to_string())?
                    .l()
                    .map_err(|e| e.to_string())?;
                let k = env.new_string(key).map_err(|e| e.to_string())?;
                let v = env.new_string(&encrypted).map_err(|e| e.to_string())?;
                let ed2 = env
                    .call_method(
                        &editor,
                        "putString",
                        "(Ljava/lang/String;Ljava/lang/String;)Landroid/content/SharedPreferences$Editor;",
                        &[JValue::Object(&k), JValue::Object(&v)],
                    )
                    .map_err(|e| e.to_string())?
                    .l()
                    .map_err(|e| e.to_string())?;
                let committed = env
                    .call_method(&ed2, "commit", "()Z", &[])
                    .map_err(|e| e.to_string())?
                    .z()
                    .map_err(|e| e.to_string())?;
                if !committed {
                    return Err("Android SharedPreferences.Editor.commit() returned false".into());
                }
                Ok(())
            })
        })
    }

    fn remove_legacy_flutter_entry(env: &mut JNIEnv<'_>, app_ctx: &JObject<'_>, key: &str) {
        let _ = (|| -> Result<(), String> {
            let prefs = open_named_prefs(env, app_ctx, LEGACY_FLUTTER_PREFS_NAME)?;
            if prefs.is_null() {
                return Ok(());
            }
            let editor = env
                .call_method(
                    &prefs,
                    "edit",
                    "()Landroid/content/SharedPreferences$Editor;",
                    &[],
                )
                .map_err(|e| e.to_string())?
                .l()
                .map_err(|e| e.to_string())?;
            if editor.is_null() {
                return Ok(());
            }
            let pref_key = legacy_flutter_pref_key(key);
            let k = env.new_string(&pref_key).map_err(|e| e.to_string())?;
            let ed2 = env
                .call_method(
                    &editor,
                    "remove",
                    "(Ljava/lang/String;)Landroid/content/SharedPreferences$Editor;",
                    &[JValue::Object(&k)],
                )
                .map_err(|e| e.to_string())?
                .l()
                .map_err(|e| e.to_string())?;
            if !ed2.is_null() {
                let _ = env.call_method(&ed2, "commit", "()Z", &[]);
            }
            Ok(())
        })();
        if env.exception_check().unwrap_or(false) {
            let _ = env.exception_clear();
        }
    }

    pub(super) fn remove(key: &str) -> Result<(), String> {
        with_android_ctx(|env, app_ctx| {
            // Best-effort clear any legacy FlutterSecureStorage entry for this key so
            // logout cannot silently re-authenticate from stale pre-migration credentials.
            remove_legacy_flutter_entry(env, app_ctx, key);

            let prefs = open_prefs(env, app_ctx)?;
            let editor = env
                .call_method(
                    &prefs,
                    "edit",
                    "()Landroid/content/SharedPreferences$Editor;",
                    &[],
                )
                .map_err(|e| e.to_string())?
                .l()
                .map_err(|e| e.to_string())?;
            let k = env.new_string(key).map_err(|e| e.to_string())?;
            let ed2 = env
                .call_method(
                    &editor,
                    "remove",
                    "(Ljava/lang/String;)Landroid/content/SharedPreferences$Editor;",
                    &[JValue::Object(&k)],
                )
                .map_err(|e| e.to_string())?
                .l()
                .map_err(|e| e.to_string())?;
            let committed = env
                .call_method(&ed2, "commit", "()Z", &[])
                .map_err(|e| e.to_string())?
                .z()
                .map_err(|e| e.to_string())?;
            if !committed {
                return Err("Android SharedPreferences.Editor.commit() returned false".into());
            }
            Ok(())
        })
    }
}

#[cfg(target_os = "android")]
impl PlatformCredentialStore {
    fn load_os_keychain() -> CoreResult<Option<StoredCredentials>> {
        Self::migrate_loaded(ACCTS[0], &[ACCTS[1]], &[ACCTS[2]], |k| {
            android_keystore::read(k).map_err(cred_err)
        })
    }
    fn save_os_keychain(creds: &StoredCredentials) -> CoreResult<()> {
        let p = serde_json::to_string(creds).map_err(|e| CoreError::Storage(e.to_string()))?;
        android_keystore::write(ACCTS[0], &p).map_err(cred_err)
    }
    fn clear_os_keychain() -> CoreResult<()> {
        let mut err_out = None;
        for k in ACCTS {
            let res = android_keystore::remove(k);
            if k == ACCTS[0]
                && let Err(e) = res
            {
                err_out = Some(cred_err(e));
            }
        }
        err_out.map_or(Ok(()), Err)
    }
}

#[cfg(target_arch = "wasm32")]
impl PlatformCredentialStore {
    fn load_os_keychain() -> CoreResult<Option<StoredCredentials>> {
        Ok(None)
    }
    fn save_os_keychain(_: &StoredCredentials) -> CoreResult<()> {
        Err(cred_err("memory-only credential store on this target"))
    }
    fn clear_os_keychain() -> CoreResult<()> {
        Ok(())
    }
}

impl PlatformCredentialStore {
    /// Loads credentials using `reader` on first access, caching ONLY successful
    /// reads (`Ok(Some(_))` or definitively missing `Ok(None)`). Temporary errors
    /// (`Err(_)`) are propagated directly without marking the cache loaded or empty
    /// so subsequent retries re-query the underlying credential store.
    pub fn load_with_reader(
        &self,
        reader: impl FnOnce() -> CoreResult<Option<StoredCredentials>>,
    ) -> CoreResult<Option<StoredCredentials>> {
        let mut g = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if !g.0 {
            let loaded = reader()?;
            g.0 = true;
            g.1 = loaded;
        }
        Ok(g.1.clone())
    }

    /// Updates in-memory credentials and persists via `writer`, propagating any
    /// underlying OS keychain error so callers can retry flushing instead of
    /// silently losing a rotated refresh token.
    pub fn save_with_writer(
        &self,
        creds: &StoredCredentials,
        writer: impl FnOnce(&StoredCredentials) -> CoreResult<()>,
    ) -> CoreResult<()> {
        *self.state.lock().unwrap_or_else(|e| e.into_inner()) = (true, Some(creds.clone()));
        writer(creds)
    }
}

impl CredentialStore for PlatformCredentialStore {
    fn is_persistent(&self) -> bool {
        if crate::is_in_memory_credential_test_mode() {
            return false;
        }
        #[cfg(any(target_os = "linux", target_os = "macos", target_os = "android"))]
        return Self::os_keychain_enabled();
        #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "android")))]
        cfg!(any(target_os = "ios", target_os = "windows"))
    }
    fn load(&self) -> CoreResult<Option<StoredCredentials>> {
        let test_mode = crate::is_in_memory_credential_test_mode();
        if !test_mode && Self::os_keychain_enabled() {
            self.load_with_reader(Self::load_os_keychain)
        } else if test_mode {
            self.load_with_reader(|| Ok(None))
        } else {
            // Native OS credential store is temporarily unavailable (e.g. Linux
            // without DBUS/libsecret or debug macOS without OS Keychain):
            // return any in-memory credentials without permanently caching empty.
            let g = self.state.lock().unwrap_or_else(|e| e.into_inner());
            Ok(g.1.clone())
        }
    }
    fn save(&self, creds: &StoredCredentials) -> CoreResult<()> {
        self.save_with_writer(creds, |c| {
            if !crate::is_in_memory_credential_test_mode() && Self::os_keychain_enabled() {
                Self::save_os_keychain(c)
            } else {
                Ok(())
            }
        })
    }
    fn clear(&self) -> CoreResult<()> {
        *self.state.lock().unwrap_or_else(|e| e.into_inner()) = (true, None);
        if crate::is_in_memory_credential_test_mode() || !Self::os_keychain_enabled() {
            Ok(())
        } else {
            Self::clear_os_keychain()
        }
    }
}

pub fn format_desktop_badge_label(unread_count: u32) -> String {
    match unread_count {
        0 => String::new(),
        1..=99 => unread_count.to_string(),
        _ => "99+".to_string(),
    }
}

pub fn format_desktop_window_title(unread_count: u32, include_count_in_title: bool) -> String {
    if !include_count_in_title || unread_count == 0 {
        "OarChat".to_string()
    } else {
        format!("({}) OarChat", format_desktop_badge_label(unread_count))
    }
}

/// Rasterized side length (px) for full-color Windows/Linux tray icon bitmaps.
/// 96 is the exact least common multiple of Linux StatusNotifierItem's `[16, 24, 32]`
/// icon sizes so downsampling uses exact integer box averages (6×, 4×, 3×) without
/// softening thin curves, while remaining crisp on Windows HiDPI trays.
const DESKTOP_TRAY_BITMAP_SIDE: u32 = 96;

pub fn desktop_tray_svg(
    template_monochrome: bool,
    unread_count: u32,
    focus_active: bool,
) -> String {
    oarchat_theme::desktop_tray_icon_svg(template_monochrome, unread_count > 0, focus_active)
}

/// Converts premultiplied RGBA8 (as returned by `nsh_core::svg::rasterize`) in place to
/// straight (unpremultiplied) RGBA8 (as expected by `nsh_core::element::ImageSrc::rgba`).
fn unpremultiply_rgba_in_place(pixels: &mut [u8]) {
    for px in pixels.as_chunks_mut::<4>().0 {
        let a = px[3];
        if a == 0 {
            px[0] = 0;
            px[1] = 0;
            px[2] = 0;
        } else if a < 255 {
            let alpha = u32::from(a);
            let half = alpha / 2;
            for c in &mut px[..3] {
                *c = ((u32::from(*c) * 255 + half) / alpha).min(255) as u8;
            }
        }
    }
}

/// Rasterizes the full-color desktop tray icon SVG into straight RGBA8 pixels.
///
/// NSH desktop backends (`nsh-platform-linux` and `nsh-platform-windows`) treat SVG
/// tray icons (`Natural::Vector`) as monochrome alpha-mask templates and overwrite all
/// RGB channels with solid black (Light scheme) or white (Dark scheme). Passing a
/// rasterized bitmap (`Natural::Pixels`) preserves the carbon ceramic squircle, white
/// twin-oar mark, and red unread indicator across both light and dark panels (including
/// GNOME's permanently black top bar under a Light desktop theme).
pub fn desktop_tray_bitmap_rgba(
    unread_count: u32,
    focus_active: bool,
) -> Option<(u32, u32, Vec<u8>)> {
    let svg = desktop_tray_svg(false, unread_count, focus_active);
    let mut raster = nsh_core::svg::rasterize(svg.as_bytes(), DESKTOP_TRAY_BITMAP_SIDE).ok()?;
    if raster.width == 0
        || raster.height == 0
        || raster.pixels.len() != (raster.width as usize) * (raster.height as usize) * 4
    {
        return None;
    }
    unpremultiply_rgba_in_place(&mut raster.pixels);
    Some((raster.width, raster.height, raster.pixels))
}

#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux", test))]
fn desktop_tray_icon_src(
    template_monochrome: bool,
    unread_count: u32,
    focus_active: bool,
) -> nsh_core::element::ImageSrc {
    use nsh_core::element::ImageSrc;
    if template_monochrome {
        return ImageSrc::svg_markup(&desktop_tray_svg(true, unread_count, focus_active));
    }
    let state_idx: usize = if focus_active {
        2
    } else if unread_count > 0 {
        1
    } else {
        0
    };
    thread_local! {
        static BITMAP_CACHE: std::cell::RefCell<[Option<ImageSrc>; 3]> =
            const { std::cell::RefCell::new([None, None, None]) };
    }
    BITMAP_CACHE.with(|cache| {
        let mut slots = cache.borrow_mut();
        if let Some(cached) = &slots[state_idx] {
            return cached.clone();
        }
        let src = match desktop_tray_bitmap_rgba(unread_count, focus_active) {
            Some((w, h, pixels)) => ImageSrc::rgba(w, h, pixels),
            None => ImageSrc::svg_markup(&desktop_tray_svg(false, unread_count, focus_active)),
        };
        slots[state_idx] = Some(src.clone());
        src
    })
}

pub fn build_tray_title_runs(
    unread_count: u32,
    unread_mentions: u32,
    focus_active: bool,
    dark_appearance: bool,
) -> Vec<nsh_core::desktop::TrayTitleRun> {
    use nsh_core::desktop::TrayTitleRun;
    if focus_active {
        return vec![TrayTitleRun::new(" \u{263E}")];
    }
    if unread_count == 0 {
        return Vec::new();
    }
    let badge = format_desktop_badge_label(unread_count);
    let label = format!(" {badge}");
    if unread_mentions > 0 {
        let pal = if dark_appearance {
            oarchat_theme::TidePalette::dark()
        } else {
            oarchat_theme::TidePalette::light()
        };
        vec![TrayTitleRun::new(label).color(oarchat_ui::to_nsh_color(pal.red))]
    } else {
        vec![TrayTitleRun::new(label)]
    }
}

#[cfg(target_os = "macos")]
mod macos_badge {
    use block2::RcBlock;
    use objc2::{
        MainThreadMarker, msg_send,
        rc::Retained,
        runtime::{AnyClass, AnyObject},
    };
    use std::ffi::CString;
    use std::sync::atomic::{AtomicU64, Ordering};

    #[link(name = "AppKit", kind = "framework")]
    unsafe extern "C" {
        static NSApp: *mut AnyObject;
    }

    #[link(name = "UserNotifications", kind = "framework")]
    unsafe extern "C" {}

    static BADGE_SYNC_SEQ: AtomicU64 = AtomicU64::new(0);

    pub(super) fn next_sync_seq() -> u64 {
        BADGE_SYNC_SEQ
            .fetch_add(1, Ordering::AcqRel)
            .wrapping_add(1)
    }

    pub(super) fn is_latest_seq(seq: u64) -> bool {
        BADGE_SYNC_SEQ.load(Ordering::Acquire) == seq
    }

    pub(super) fn format_badge_count_label(unread_count: u32) -> Option<String> {
        (unread_count > 0).then(|| unread_count.min(9999).to_string())
    }

    pub(super) fn apply_on_main_thread(unread_count: u32, seq: u64, force_redraw: bool) {
        if !is_latest_seq(seq) {
            return;
        }
        // In Headless tests (`nsh-testing`), `run_on_main_thread` executes on the
        // engine worker thread (`MainThreadMarker::new() == None`), so bail out
        // cleanly without touching AppKit.
        if MainThreadMarker::new().is_none() {
            return;
        }
        // SAFETY: `NSApp` is AppKit's global application pointer; checking for null
        // guarantees unit tests never lazily initialize `NSApplication`.
        let app = unsafe { NSApp };
        if app.is_null() {
            return;
        }

        let clamped = unread_count.min(9999);
        let label_text = format_badge_count_label(clamped);

        // 1. Update AppKit's `NSDockTile` and explicitly commit via `[tile display]`.
        //    When `force_redraw` is requested for a positive count (e.g. after permission
        //    recovery or lifecycle transition), clear the label first to bypass AppKit's
        //    same-value no-op cache if the Dock process restarted.
        unsafe {
            let tile: Option<Retained<AnyObject>> = msg_send![app, dockTile];
            if let Some(tile) = tile {
                let ns_label: Option<Retained<AnyObject>> = label_text.as_deref().and_then(|s| {
                    let cls = AnyClass::get(c"NSString")?;
                    let c_str = CString::new(s).ok()?;
                    msg_send![cls, stringWithUTF8String: c_str.as_ptr()]
                });
                if force_redraw && ns_label.is_some() {
                    let () = msg_send![&*tile, setBadgeLabel: None::<&AnyObject>];
                }
                let () = msg_send![&*tile, setBadgeLabel: ns_label.as_deref()];
                let () = msg_send![&*tile, display];
            }
        }

        // 2. Mirror the exact count through `UNUserNotificationCenter.setBadgeCount:`
        //    (macOS 13+) when running inside an app bundle (`bundleIdentifier != nil`)
        //    so `usernoted` and the Dock stay synchronized under App Sandbox / modern macOS.
        //    Never touch `currentNotificationCenter` without a bundle identifier, because
        //    Apple's framework raises an Objective-C exception in unbundled executables.
        unsafe {
            let has_bundle_id = AnyClass::get(c"NSBundle")
                .and_then(|cls| -> Option<Retained<AnyObject>> { msg_send![cls, mainBundle] })
                .and_then(|bundle| -> Option<Retained<AnyObject>> {
                    msg_send![&*bundle, bundleIdentifier]
                })
                .is_some();
            if !has_bundle_id {
                return;
            }
            let Some(center_cls) = AnyClass::get(c"UNUserNotificationCenter") else {
                return;
            };
            let center: Option<Retained<AnyObject>> =
                msg_send![center_cls, currentNotificationCenter];
            let Some(center) = center else {
                return;
            };
            let responds: bool = msg_send![
                &*center,
                respondsToSelector: objc2::sel!(setBadgeCount:withCompletionHandler:)
            ];
            if !responds {
                return;
            }
            let done = RcBlock::new(move |_error: *mut AnyObject| {});
            let () = msg_send![
                &*center,
                setBadgeCount: clamped as isize,
                withCompletionHandler: &*done
            ];
        }
    }
}

/// Synchronizes the application's OS icon badge count through NSH's ordered
/// notification command pipeline (`NSDockTile.badgeLabel` on macOS,
/// `UNUserNotificationCenter.setBadgeCount:` on iOS, and badge commands on
/// Android/Web). On macOS, also queues a serialized `run_on_main_thread` pass
/// immediately after the NSH batch to commit `[NSDockTile display]` and mirror
/// the count to `UNUserNotificationCenter.setBadgeCount:` (macOS 13+) when
/// bundled, without risking out-of-order Dock races or unpumped GCD queues in
/// headless test runs.
pub fn sync_app_badge(unread_count: u32) {
    sync_app_badge_with_redraw(unread_count, false);
}

/// Like [`sync_app_badge`], with `force_redraw = true` forcing a macOS
/// `NSDockTile` refresh even when the numeric badge value did not change
/// (e.g. after notification permission recovery or app background/foreground transitions).
pub fn sync_app_badge_with_redraw(unread_count: u32, force_redraw: bool) {
    nsh_core::prelude::set_badge(unread_count);
    #[cfg(target_os = "macos")]
    {
        let seq = macos_badge::next_sync_seq();
        // Dropping `OnMainThread` does not cancel the queued main-thread task.
        drop(nsh_core::prelude::run_on_main_thread(move || {
            macos_badge::apply_on_main_thread(unread_count, seq, force_redraw);
        }));
    }
    #[cfg(not(target_os = "macos"))]
    let _ = force_redraw;
}

pub fn dispatch_native_notification(id: &str, title: &str, body: &str, silent: bool) {
    dispatch_native_notification_with_status(id, title, body, silent, |_| {});
}

pub fn dispatch_native_notification_with_status<F>(
    id: &str,
    title: &str,
    body: &str,
    silent: bool,
    on_permission: F,
) where
    F: FnOnce(nsh_core::notifications::NotificationPermission) + 'static,
{
    #[cfg(not(target_arch = "wasm32"))]
    thread_local! {
        static AUTO_REQUEST_ATTEMPTED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    }
    let notif = nsh_core::notifications::Notification::new(id, title, body).silent(silent);
    nsh_core::prelude::spawn(async move {
        use nsh_core::notifications::NotificationPermission as Perm;
        #[allow(unused_mut)]
        let mut perm = nsh_core::prelude::notification_permission().await;
        // On Web (`wasm32`), never invoke `Notification.requestPermission()` outside an
        // explicit user gesture (incoming WS messages are non-gesture events).
        #[cfg(not(target_arch = "wasm32"))]
        if perm == Perm::Default && !AUTO_REQUEST_ATTEMPTED.with(|f| f.replace(true)) {
            perm = nsh_core::prelude::request_notification_permission().await;
        }
        on_permission(perm);
        if perm == Perm::Granted {
            let _ = nsh_core::prelude::show_notification(notif).await;
        }
    });
}

#[cfg(target_os = "macos")]
const MACOS_NOTIFICATION_SETTINGS_URLS: [&str; 2] = [
    "x-apple.systempreferences:com.apple.Notifications-Settings.extension",
    "x-apple.systempreferences:com.apple.preference.notifications",
];

#[cfg(target_os = "macos")]
fn open_macos_system_url(url_str: &str) -> bool {
    use objc2::{
        msg_send,
        rc::Retained,
        runtime::{AnyClass, AnyObject, Bool},
    };
    use std::ffi::CString;

    let Ok(c_url) = CString::new(url_str) else {
        return false;
    };
    unsafe {
        let (Some(ns_str_cls), Some(ns_url_cls), Some(ws_cls)) = (
            AnyClass::get(c"NSString"),
            AnyClass::get(c"NSURL"),
            AnyClass::get(c"NSWorkspace"),
        ) else {
            return false;
        };
        let ns_str: Option<Retained<AnyObject>> =
            msg_send![ns_str_cls, stringWithUTF8String: c_url.as_ptr()];
        let Some(ns_str) = ns_str else {
            return false;
        };
        let ns_url: Option<Retained<AnyObject>> = msg_send![ns_url_cls, URLWithString: &*ns_str];
        let Some(ns_url) = ns_url else {
            return false;
        };
        let workspace: Option<Retained<AnyObject>> = msg_send![ws_cls, sharedWorkspace];
        let Some(workspace) = workspace else {
            return false;
        };
        let opened: Bool = msg_send![&*workspace, openURL: &*ns_url];
        opened.as_bool()
    }
}

/// Opens the OS-native notification settings page on desktop platforms where
/// `nsh_core::prelude::open_app_settings()` is unavailable (`macOS`, `Windows`,
/// `Linux`). Returns `true` if a system settings target was launched.
pub fn open_system_notification_settings() -> bool {
    #[cfg(target_os = "macos")]
    {
        dispatch2::DispatchQueue::main().exec_async(|| {
            for url in MACOS_NOTIFICATION_SETTINGS_URLS {
                if open_macos_system_url(url) {
                    break;
                }
            }
        });
        true
    }
    #[cfg(target_os = "windows")]
    {
        use std::ffi::OsStr;
        use std::os::windows::ffi::OsStrExt;
        use windows_sys::Win32::System::Com::{
            COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoInitializeEx, CoUninitialize,
        };
        use windows_sys::Win32::UI::Shell::ShellExecuteW;

        struct ComGuard(bool);
        impl Drop for ComGuard {
            fn drop(&mut self) {
                if self.0 {
                    unsafe { CoUninitialize() };
                }
            }
        }

        let verb: Vec<u16> = OsStr::new("open").encode_wide().chain(Some(0)).collect();
        let target: Vec<u16> = OsStr::new("ms-settings:notifications")
            .encode_wide()
            .chain(Some(0))
            .collect();
        let res = unsafe {
            let hr_co = CoInitializeEx(
                std::ptr::null(),
                (COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) as u32,
            );
            // S_OK (0) or S_FALSE (1) must be paired with CoUninitialize;
            // RPC_E_CHANGED_MODE (0x80010106) means COM is already initialized on this thread.
            let should_uninit = hr_co == 0 || hr_co == 1;
            if hr_co < 0 && hr_co != -2147417850 {
                return false;
            }
            let _com_guard = ComGuard(should_uninit);
            ShellExecuteW(
                std::ptr::null_mut(),
                verb.as_ptr(),
                target.as_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                1,
            )
        };
        (res as isize) > 32
    }
    #[cfg(all(target_os = "linux", not(target_env = "ohos")))]
    {
        for (cmd, args) in [
            ("gnome-control-center", &["notifications"][..]),
            ("kcmshell6", &["kcm_notifications"][..]),
            ("kcmshell5", &["kcm_notifications"][..]),
        ] {
            if std::process::Command::new(cmd).args(args).spawn().is_ok() {
                return true;
            }
        }
        false
    }
    #[cfg(not(any(
        target_os = "macos",
        target_os = "windows",
        all(target_os = "linux", not(target_env = "ohos"))
    )))]
    {
        false
    }
}

/// Applies the platform-native desktop status-bar / system-tray icon, live title runs,
/// tooltip, and menu across macOS, Windows, and Linux.
///
/// - **macOS**: monochrome template twin-oar SVG + live unread/DND `TrayTitleRun`; omits
///   `on_click` so left-click opens the rich native menu directly per macOS HIG.
/// - **Windows / Linux**: full-color rasterized carbon ceramic squircle RGBA bitmap (+ red
///   unread dot when `unread_count > 0`), bypassing NSH's monochrome SVG template tinting so
///   the icon stays crisp on both Light and Dark panels (including GNOME's black top bar);
///   left-click invokes `on_primary_click` to restore/focus the main window and right-click
///   opens the tray menu (Linux panels also show `TrayTitleRun`).
pub fn apply_desktop_tray(
    tooltip: &str,
    unread_count: u32,
    unread_mentions: u32,
    focus_active: bool,
    menu: Vec<nsh_core::element::desktop::MenuItem>,
    on_primary_click: impl Fn() + 'static,
) {
    #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
    {
        use nsh_core::desktop::TrayTitlePlacement;
        use nsh_core::element::desktop::{set_tray, tray};
        let is_mac = cfg!(target_os = "macos");
        let icon = desktop_tray_icon_src(is_mac, unread_count, focus_active);
        let mut t = tray()
            .icon(icon)
            .tooltip(tooltip)
            .title_placement(TrayTitlePlacement::Right)
            .menu(menu);
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        {
            let dark_bar = nsh_core::prelude::dark();
            let runs = build_tray_title_runs(unread_count, unread_mentions, focus_active, dark_bar);
            if !runs.is_empty() {
                t = t.title(runs);
            }
        }
        #[cfg(target_os = "windows")]
        let _ = unread_mentions;
        #[cfg(not(target_os = "macos"))]
        {
            t = t.on_click(move |_| on_primary_click());
        }
        #[cfg(target_os = "macos")]
        let _ = on_primary_click;
        set_tray(t);
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
    let _ = (
        tooltip,
        unread_count,
        unread_mentions,
        focus_active,
        menu,
        on_primary_click,
    );
}

pub fn setup_desktop_tray(tooltip: &str, show_label: &str, quit_label: &str) {
    #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
    {
        use nsh_core::element::desktop::{MenuItem as MI, current_window, quit};
        let win = current_window();
        let show_win = win.clone();
        let show = move || {
            show_win.show();
            show_win.focus();
        };
        let click_win = win;
        let menu = vec![
            MI::new(show_label).on_select(show),
            MI::separator(),
            MI::new(quit_label).on_select(quit),
        ];
        apply_desktop_tray(tooltip, 0, 0, false, menu, move || {
            click_win.show();
            click_win.focus();
        });
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
    let _ = (tooltip, show_label, quit_label);
}

pub fn parse_incoming_deep_link(raw_url: &str) -> Option<ParsedOarChatLink> {
    parse_oarchat_link(raw_url)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NativeNavPopOutcome {
    /// UIKit started a native `UINavigationController` pop transition while keeping
    /// the outgoing screen's subviews intact; NSH will emit `on_dismiss` when done.
    Popped,
    /// A navigation transition is already in flight; duplicate tap was ignored to
    /// prevent double-pop / deferred second animation.
    InFlight,
    /// No active poppable native navigation stack exists on this platform or state;
    /// caller should execute its Rust route-state fallback directly.
    Unavailable,
}

/// Triggers a native iOS `UINavigationController::popViewControllerAnimated`
/// so custom mobile `←` buttons run the exact same live-view transition as
/// native interactive swipe-back instead of tearing down subviews before
/// `setViewControllers:animated:` runs.
pub fn pop_native_navigation_screen<F>(animated: bool, on_result: F)
where
    F: FnOnce(NativeNavPopOutcome) + Send + 'static,
{
    #[cfg(target_os = "ios")]
    {
        dispatch2::DispatchQueue::main().exec_async(move || {
            on_result(ios_pop_active_nav_controller(animated));
        });
    }
    #[cfg(not(target_os = "ios"))]
    {
        let _ = animated;
        on_result(NativeNavPopOutcome::Unavailable);
    }
}

/// Conservatively recovers an orphaned iOS modal presentation state on foreground resume
/// (e.g., if a system sheet extension crashed or left `RootController` scaled/dimmed with
/// no visible sheet on screen). No-op on non-iOS platforms.
pub fn recover_orphaned_ios_presentation_if_needed() {
    #[cfg(target_os = "ios")]
    {
        let when = dispatch2::DispatchTime::NOW.time(250_000_000);
        let _ = dispatch2::DispatchQueue::main().after(when, || {
            share::ios_impl::recover_orphaned_presentation_on_main();
        });
    }
}

#[cfg_attr(not(target_os = "ios"), allow(dead_code))]
pub(crate) const fn evaluate_ios_nav_pop_guard(
    root_has_presented: bool,
    root_being_presented: bool,
    root_being_dismissed: bool,
    root_has_transition_coordinator: bool,
    nav_has_transition_coordinator: bool,
) -> Option<NativeNavPopOutcome> {
    if root_has_presented
        || root_being_presented
        || root_being_dismissed
        || root_has_transition_coordinator
        || nav_has_transition_coordinator
    {
        Some(NativeNavPopOutcome::InFlight)
    } else {
        None
    }
}

#[cfg(target_os = "ios")]
fn ios_pop_active_nav_controller(animated: bool) -> NativeNavPopOutcome {
    use objc2::{
        msg_send,
        rc::Retained,
        runtime::{AnyClass, AnyObject, Bool},
    };

    unsafe fn find_poppable_nav(
        vc: &AnyObject,
        nav_cls: &AnyClass,
        depth: usize,
    ) -> Option<Retained<AnyObject>> {
        if depth == 0 {
            return None;
        }
        let loaded: Bool = unsafe { msg_send![vc, isViewLoaded] };
        if !loaded.as_bool() {
            return None;
        }
        let view: Option<Retained<AnyObject>> = unsafe { msg_send![vc, viewIfLoaded] };
        let view = view?;
        let hidden: Bool = unsafe { msg_send![&*view, isHidden] };
        let window: Option<Retained<AnyObject>> = unsafe { msg_send![&*view, window] };
        if hidden.as_bool() || window.is_none() {
            return None;
        }
        let children: Option<Retained<AnyObject>> = unsafe { msg_send![vc, childViewControllers] };
        if let Some(children) = children {
            let count: usize = unsafe { msg_send![&*children, count] };
            for i in (0..count).rev() {
                let child: Option<Retained<AnyObject>> =
                    unsafe { msg_send![&*children, objectAtIndex: i] };
                if let Some(child) = child
                    && let Some(found) = unsafe { find_poppable_nav(&child, nav_cls, depth - 1) }
                {
                    return Some(found);
                }
            }
        }
        let is_nav: Bool = unsafe { msg_send![vc, isKindOfClass: nav_cls] };
        if is_nav.as_bool() {
            let vcs: Option<Retained<AnyObject>> = unsafe { msg_send![vc, viewControllers] };
            let vc_count: usize = vcs.map_or(0, |a| unsafe { msg_send![&*a, count] });
            if vc_count > 1 {
                return unsafe { Retained::retain(vc as *const AnyObject as *mut AnyObject) };
            }
        }
        None
    }

    unsafe fn pick_active_window(app: &AnyObject) -> Option<Retained<AnyObject>> {
        let ws_cls = AnyClass::get(c"UIWindowScene");
        let scenes_set: Option<Retained<AnyObject>> = unsafe { msg_send![app, connectedScenes] };
        let mut fallback_win: Option<Retained<AnyObject>> = None;
        if let (Some(ws_cls), Some(scenes_set)) = (ws_cls, scenes_set) {
            let scenes: Option<Retained<AnyObject>> =
                unsafe { msg_send![&*scenes_set, allObjects] };
            if let Some(scenes) = scenes {
                let s_count: usize = unsafe { msg_send![&*scenes, count] };
                for si in 0..s_count {
                    let scene: Option<Retained<AnyObject>> =
                        unsafe { msg_send![&*scenes, objectAtIndex: si] };
                    let Some(scene) = scene else { continue };
                    let is_ws: Bool = unsafe { msg_send![&*scene, isKindOfClass: ws_cls] };
                    if !is_ws.as_bool() {
                        continue;
                    }
                    let state: isize = unsafe { msg_send![&*scene, activationState] };
                    let windows: Option<Retained<AnyObject>> =
                        unsafe { msg_send![&*scene, windows] };
                    let Some(windows) = windows else { continue };
                    let w_count: usize = unsafe { msg_send![&*windows, count] };
                    for wi in 0..w_count {
                        let win: Option<Retained<AnyObject>> =
                            unsafe { msg_send![&*windows, objectAtIndex: wi] };
                        let Some(win) = win else { continue };
                        let hidden: Bool = unsafe { msg_send![&*win, isHidden] };
                        if hidden.as_bool() {
                            continue;
                        }
                        let is_key: Bool = unsafe { msg_send![&*win, isKeyWindow] };
                        if is_key.as_bool() && state == 0 {
                            return Some(win);
                        }
                        if is_key.as_bool() || fallback_win.is_none() {
                            fallback_win = Some(win);
                        }
                    }
                }
            }
        }
        fallback_win.or_else(|| unsafe { msg_send![app, keyWindow] })
    }

    let (Some(app_cls), Some(nav_cls)) = (
        AnyClass::get(c"UIApplication"),
        AnyClass::get(c"UINavigationController"),
    ) else {
        return NativeNavPopOutcome::Unavailable;
    };
    let app: Option<Retained<AnyObject>> = unsafe { msg_send![app_cls, sharedApplication] };
    let Some(app) = app else {
        return NativeNavPopOutcome::Unavailable;
    };
    let Some(window) = (unsafe { pick_active_window(&app) }) else {
        return NativeNavPopOutcome::Unavailable;
    };
    let root: Option<Retained<AnyObject>> = unsafe { msg_send![&*window, rootViewController] };
    let Some(root) = root else {
        return NativeNavPopOutcome::Unavailable;
    };
    let root_presented: Option<Retained<AnyObject>> =
        unsafe { msg_send![&*root, presentedViewController] };
    let root_being_presented: Bool = unsafe { msg_send![&*root, isBeingPresented] };
    let root_being_dismissed: Bool = unsafe { msg_send![&*root, isBeingDismissed] };
    let root_coord: Option<Retained<AnyObject>> =
        unsafe { msg_send![&*root, transitionCoordinator] };
    // Never pop the underlying navigation stack while any native modal sheet (`PHPicker`,
    // `UIDocumentPicker`, `UIActivityViewController`, camera, alert) is presenting, open,
    // or dismissing — returning `InFlight` also prevents the caller's Rust fallback from
    // mutating `UINavigationController` underneath an active sheet.
    if let Some(blocked) = evaluate_ios_nav_pop_guard(
        root_presented.is_some(),
        root_being_presented.as_bool(),
        root_being_dismissed.as_bool(),
        root_coord.is_some(),
        false,
    ) {
        return blocked;
    }
    let Some(nav) = (unsafe { find_poppable_nav(&root, nav_cls, 16) }) else {
        return NativeNavPopOutcome::Unavailable;
    };
    let coordinator: Option<Retained<AnyObject>> =
        unsafe { msg_send![&*nav, transitionCoordinator] };
    if let Some(blocked) =
        evaluate_ios_nav_pop_guard(false, false, false, false, coordinator.is_some())
    {
        return blocked;
    }
    let top: Option<Retained<AnyObject>> = unsafe { msg_send![&*nav, topViewController] };
    if let Some(top) = top {
        let top_view: Option<Retained<AnyObject>> = unsafe { msg_send![&*top, viewIfLoaded] };
        if let Some(view) = top_view {
            let _: Bool = unsafe { msg_send![&*view, endEditing: Bool::YES] };
        }
    }
    let popped: Option<Retained<AnyObject>> =
        unsafe { msg_send![&*nav, popViewControllerAnimated: Bool::new(animated)] };
    if popped.is_some() {
        NativeNavPopOutcome::Popped
    } else {
        NativeNavPopOutcome::Unavailable
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preserves_exact_legacy_bundle_and_keystore_identifiers() {
        assert_eq!(
            LegacyUpgradeIdentifiers::MACOS_BUNDLE_ID,
            "com.omachat.omachatApp"
        );
        assert_eq!(LegacyUpgradeIdentifiers::IOS_BUNDLE_ID, "com.oarchat.app");
        assert_eq!(
            LegacyUpgradeIdentifiers::ANDROID_APPLICATION_ID,
            "com.omachat.omachat_app"
        );
        assert_eq!(
            LegacyUpgradeIdentifiers::ANDROID_KEYSTORE_ALIAS,
            "oarchat_session_aes_gcm_key"
        );
    }

    #[test]
    fn resolves_platform_chrome_insets_consistent_with_design_proposal() {
        let insets = platform_window_chrome_insets();
        #[cfg(target_os = "macos")]
        {
            assert_eq!(insets.titlebar_height, 28.0);
            assert!(insets.top_leading_inset >= 78.0);
            assert_eq!(insets.top_trailing_inset, 0.0);
        }
        #[cfg(any(target_os = "windows", target_os = "linux"))]
        {
            assert_eq!(insets.titlebar_height, 32.0);
            assert_eq!(insets.top_trailing_inset, 150.0);
            assert_eq!(
                insets.controls_side,
                oarchat_ui::WindowControlsSide::Trailing
            );
        }
        let _ = insets;
    }

    #[test]
    fn credential_store_parses_legacy_flutter_session_bundle_and_clears_cleanly() {
        let legacy = r#"{"refreshToken":"rt_legacy_123","apiBaseUrl":"https://oarchat.com"}"#;
        let parsed = PlatformCredentialStore::parse_legacy_session_json(legacy)
            .expect("legacy session bundle parsed");
        assert_eq!(parsed.refresh_token, "rt_legacy_123");
        assert_eq!(parsed.api_base_url, "https://api.oarchat.com");

        let missing_origin = r#"{"refreshToken":"rt_legacy_456"}"#;
        let parsed_default = PlatformCredentialStore::parse_legacy_session_json(missing_origin)
            .expect("legacy session bundle without apiBaseUrl parsed");
        assert_eq!(parsed_default.api_base_url, "https://api.oarchat.com");

        let store = PlatformCredentialStore::new();
        store.save(&parsed).expect("save in memory");
        assert_eq!(store.load().expect("load"), Some(parsed));
        store.clear().expect("clear");
        assert_eq!(store.load().expect("load after clear"), None);
    }

    #[test]
    fn credential_store_temporary_read_error_is_not_cached_and_retries_cleanly() {
        let store = PlatformCredentialStore::new();
        let calls = std::cell::Cell::new(0u32);
        let err = store.load_with_reader(|| {
            calls.set(calls.get() + 1);
            Err(cred_err("temporary keychain denial (-25308)"))
        });
        assert!(
            err.is_err(),
            "temporary keychain failure must propagate Err instead of returning Ok(None)"
        );
        assert_eq!(calls.get(), 1);

        let expected = StoredCredentials {
            refresh_token: "rt_recovered_after_unlock".into(),
            api_base_url: "https://api.oarchat.com".into(),
            user_id: Some(uuid::Uuid::from_u128(0xC001)),
        };
        let recovered = store
            .load_with_reader(|| {
                calls.set(calls.get() + 1);
                Ok(Some(expected.clone()))
            })
            .expect("retry after temporary failure must re-query reader");
        assert_eq!(calls.get(), 2);
        assert_eq!(recovered, Some(expected.clone()));

        // Subsequent reads hit the cache without re-invoking the reader.
        let cached = store
            .load_with_reader(|| {
                calls.set(calls.get() + 1);
                Ok(None)
            })
            .expect("cached load succeeds");
        assert_eq!(calls.get(), 2);
        assert_eq!(cached, Some(expected));

        // Definitively missing credentials (`Ok(None)`) cache empty cleanly.
        let empty_store = PlatformCredentialStore::new();
        let empty_calls = std::cell::Cell::new(0u32);
        assert_eq!(
            empty_store
                .load_with_reader(|| {
                    empty_calls.set(empty_calls.get() + 1);
                    Ok(None)
                })
                .expect("missing credentials return Ok(None)"),
            None
        );
        assert_eq!(
            empty_store
                .load_with_reader(|| {
                    empty_calls.set(empty_calls.get() + 1);
                    Err(cred_err("should not be called once definitively empty"))
                })
                .expect("definitively empty result is cached"),
            None
        );
        assert_eq!(empty_calls.get(), 1);
    }

    #[test]
    fn save_with_writer_propagates_os_keychain_errors_while_updating_memory() {
        let store = PlatformCredentialStore::new();
        let creds = StoredCredentials {
            refresh_token: "rt_rotated_v2".into(),
            api_base_url: "https://api.oarchat.com".into(),
            user_id: Some(uuid::Uuid::from_u128(0xABCD)),
        };
        let err = store.save_with_writer(&creds, |_| Err(cred_err("keychain locked (-25308)")));
        assert!(
            err.is_err(),
            "OS keychain write failure must propagate so callers can retry"
        );
        // In-memory state must still hold the rotated token for the running session.
        assert_eq!(store.load().unwrap(), Some(creds.clone()));
        assert!(store.save_with_writer(&creds, |_| Ok(())).is_ok());
    }

    #[test]
    fn video_backend_reports_clean_display_name() {
        assert!(!active_video_backend().display_name().is_empty());
    }

    #[test]
    fn select_highest_refresh_mode_picks_240hz_same_resolution_only() {
        let modes = [
            DisplayRefreshMode {
                mode_id: 1,
                physical_width: 1080,
                physical_height: 2400,
                refresh_rate: 60.0,
            },
            DisplayRefreshMode {
                mode_id: 2,
                physical_width: 1080,
                physical_height: 2400,
                refresh_rate: 120.0,
            },
            DisplayRefreshMode {
                mode_id: 3,
                physical_width: 1080,
                physical_height: 2400,
                refresh_rate: 240.0,
            },
            // Higher refresh at different resolution must be ignored to avoid scaling artifacts.
            DisplayRefreshMode {
                mode_id: 4,
                physical_width: 720,
                physical_height: 1600,
                refresh_rate: 360.0,
            },
        ];
        let chosen = select_highest_refresh_mode(1080, 2400, 60.0, &modes)
            .expect("must pick 240Hz mode at matching resolution");
        assert_eq!(chosen.mode_id, 3);
        assert_eq!(chosen.refresh_rate, 240.0);
        assert!(
            select_highest_refresh_mode(1080, 2400, 240.0, &modes).is_none(),
            "already at highest refresh rate returns None"
        );
    }

    #[cfg(any(target_os = "macos", target_os = "ios"))]
    #[test]
    fn apple_keychain_services_are_unique_and_denial_codes_short_circuit() {
        let services = PlatformCredentialStore::keychain_services();
        let unique: std::collections::BTreeSet<_> = services.iter().copied().collect();
        assert_eq!(unique.len(), services.len());
        assert!(PlatformCredentialStore::is_keychain_access_denied(-128));
        assert!(PlatformCredentialStore::is_keychain_access_denied(-25293));
        assert!(PlatformCredentialStore::is_keychain_access_denied(-25308));
        assert!(!PlatformCredentialStore::is_keychain_access_denied(-25300));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn exclude_path_from_backup_sets_apple_backup_exclusion_flag() {
        use objc2::msg_send;
        use objc2::rc::Retained;
        use objc2::runtime::{AnyClass, AnyObject, Bool};
        use std::ffi::CString;

        let dir =
            std::env::temp_dir().join(format!("oarchat-backup-excl-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).expect("create temp cache dir");
        exclude_path_from_backup(&dir);

        let c_path = CString::new(dir.to_str().expect("utf8 path")).expect("cstring");
        let excluded = unsafe {
            let ns_str_cls = AnyClass::get(c"NSString").expect("NSString");
            let ns_url_cls = AnyClass::get(c"NSURL").expect("NSURL");
            let ns_path: Retained<AnyObject> =
                msg_send![ns_str_cls, stringWithUTF8String: c_path.as_ptr()];
            let url: Retained<AnyObject> =
                msg_send![ns_url_cls, fileURLWithPath: &*ns_path, isDirectory: Bool::YES];
            let key_str: Retained<AnyObject> = msg_send![
                ns_str_cls,
                stringWithUTF8String: c"NSURLIsExcludedFromBackupKey".as_ptr()
            ];
            let mut val: *mut AnyObject = std::ptr::null_mut();
            let mut err: *mut AnyObject = std::ptr::null_mut();
            let ok: Bool = msg_send![
                &*url,
                getResourceValue: &mut val,
                forKey: &*key_str,
                error: &mut err
            ];
            assert!(ok.as_bool(), "getResourceValue must succeed");
            assert!(!val.is_null(), "backup exclusion value must be non-null");
            let b: Bool = msg_send![val, boolValue];
            b.as_bool()
        };
        assert!(
            excluded,
            "exclude_path_from_backup must set NSURLIsExcludedFromBackupKey = YES"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn desktop_tray_svg_title_runs_and_window_title_cover_all_desktop_os_states() {
        // 1. macOS monochrome template SVG: transparent background (no squircle rect), twin-oar paths, DND alpha dimming.
        let mac_idle = desktop_tray_svg(true, 0, false);
        assert!(mac_idle.contains("<svg") && mac_idle.contains("viewBox=\"0 0 64 64\""));
        assert!(
            !mac_idle.contains("<rect"),
            "macOS template icon must have transparent background"
        );
        assert!(mac_idle.contains("fill-opacity=\"1\""));
        let mac_dnd = desktop_tray_svg(true, 9, true);
        assert!(
            mac_dnd.contains("fill-opacity=\"0.45\""),
            "macOS DND template icon must dim"
        );

        // 2. Windows / Linux color squircle SVG: high-contrast squircle + unread red dot toggling.
        let win_idle = desktop_tray_svg(false, 0, false);
        assert!(win_idle.contains("<rect") && !win_idle.contains("<circle"));
        let win_unread = desktop_tray_svg(false, 5, false);
        assert!(win_unread.contains("<rect") && win_unread.contains("<circle"));
        let win_dnd = desktop_tray_svg(false, 5, true);
        assert!(
            !win_dnd.contains("<circle"),
            "Windows/Linux tray icon must suppress unread dot while Focus Mode is active"
        );
        assert!(win_dnd.contains("fill-opacity=\"0.55\""));

        // 3. Badge & window title formatting across macOS (no count in title) and Windows/Linux.
        assert_eq!(format_desktop_badge_label(0), "");
        assert_eq!(format_desktop_badge_label(7), "7");
        assert_eq!(format_desktop_badge_label(99), "99");
        assert_eq!(format_desktop_badge_label(142), "99+");
        assert_eq!(format_desktop_window_title(5, false), "OarChat");
        assert_eq!(format_desktop_window_title(0, true), "OarChat");
        assert_eq!(format_desktop_window_title(5, true), "(5) OarChat");
        assert_eq!(format_desktop_window_title(120, true), "(99+) OarChat");

        // 4. Tray title runs (macOS menu bar / Linux AppIndicator).
        assert!(build_tray_title_runs(0, 0, false, false).is_empty());
        let plain = build_tray_title_runs(3, 0, false, false);
        assert_eq!(plain.len(), 1);
        assert_eq!(plain[0].text, " 3");
        assert!(
            plain[0].color.is_none(),
            "regular unread count must use plain adaptive menu bar ink"
        );
        let mention_dark = build_tray_title_runs(120, 2, false, true);
        let mention_light = build_tray_title_runs(120, 2, false, false);
        assert_eq!(mention_dark[0].text, " 99+");
        assert!(mention_dark[0].color.is_some());
        assert_ne!(mention_dark[0].color, mention_light[0].color);
        let dnd_runs = build_tray_title_runs(42, 4, true, false);
        assert_eq!(dnd_runs.len(), 1);
        assert_eq!(dnd_runs[0].text, " \u{263E}");
        assert!(dnd_runs[0].color.is_none());
    }

    #[test]
    fn desktop_tray_bitmap_preserves_full_color_and_bypasses_svg_template_tinting() {
        // 1. Premultiplied -> straight RGBA unpremultiplication accuracy.
        let mut sample = vec![
            12, 34, 56, 0, // transparent -> zeroed RGB
            220, 38, 38, 255, // opaque -> unchanged
            128, 64, 0, 128, // half-alpha -> exact unpremultiplied
        ];
        unpremultiply_rgba_in_place(&mut sample);
        assert_eq!(&sample[0..4], &[0, 0, 0, 0]);
        assert_eq!(&sample[4..8], &[220, 38, 38, 255]);
        assert_eq!(&sample[8..12], &[255, 128, 0, 128]);

        // 2. Rasterized bitmap dimensions, transparency, multi-tone contrast, unread dot, and DND dimming.
        let (w, h, idle) = desktop_tray_bitmap_rgba(0, false).expect("idle bitmap");
        assert_eq!((w, h), (DESKTOP_TRAY_BITMAP_SIDE, DESKTOP_TRAY_BITMAP_SIDE));
        assert_eq!(idle.len(), (w * h * 4) as usize);
        assert_eq!(
            idle[3], 0,
            "rounded squircle corner (0,0) must stay transparent"
        );

        let count_pixels = |buf: &[u8], pred: fn(&[u8; 4]) -> bool| -> usize {
            buf.as_chunks::<4>().0.iter().filter(|px| pred(px)).count()
        };
        let is_carbon_bg = |px: &[u8; 4]| px[3] > 240 && px[0] < 50 && px[1] < 50 && px[2] < 55;
        let is_bright_white =
            |px: &[u8; 4]| px[3] > 240 && px[0] > 235 && px[1] > 235 && px[2] > 235;
        let is_unread_red = |px: &[u8; 4]| px[3] > 220 && px[0] > 180 && px[1] < 80 && px[2] < 80;

        assert!(
            count_pixels(&idle, is_carbon_bg) > 1000,
            "idle tray icon must contain carbon ceramic squircle fill"
        );
        assert!(
            count_pixels(&idle, is_bright_white) > 500,
            "idle tray icon must contain crisp white twin-oar mark"
        );
        assert_eq!(
            count_pixels(&idle, is_unread_red),
            0,
            "idle tray icon must not draw unread red dot"
        );

        let (uw, uh, unread) = desktop_tray_bitmap_rgba(5, false).expect("unread bitmap");
        assert_eq!((uw, uh), (w, h));
        assert!(
            count_pixels(&unread, is_unread_red) > 100,
            "unread tray icon must render red notification dot in full color"
        );

        let (dw, dh, dnd) = desktop_tray_bitmap_rgba(5, true).expect("dnd bitmap");
        assert_eq!((dw, dh), (w, h));
        assert_eq!(
            count_pixels(&dnd, is_unread_red),
            0,
            "Focus Mode tray icon must suppress unread red dot"
        );
        assert!(
            count_pixels(&dnd, is_bright_white) < count_pixels(&idle, is_bright_white),
            "Focus Mode tray icon must dim twin-oar brightness"
        );

        // 3. Icon source routing & cache reuse: macOS uses SVG template, Linux/Windows use cached RGBA bitmap.
        let mac_src = desktop_tray_icon_src(true, 0, false);
        assert!(
            format!("{mac_src:?}").contains("data:image/svg+xml,"),
            "macOS must continue passing template SVG markup"
        );

        let linux_idle = desktop_tray_icon_src(false, 0, false);
        assert!(
            !format!("{linux_idle:?}").contains("data:image/svg+xml,"),
            "Linux/Windows must pass rasterized RGBA bitmap (not SVG) to bypass NSH template tinting"
        );
        let linux_unread_a = desktop_tray_icon_src(false, 1, false);
        let linux_unread_b = desktop_tray_icon_src(false, 42, false);
        assert_eq!(
            linux_unread_a, linux_unread_b,
            "visually identical unread states must reuse the cached RGBA ImageSrc"
        );
        let linux_dnd = desktop_tray_icon_src(false, 42, true);
        assert_ne!(linux_idle, linux_unread_a);
        assert_ne!(linux_unread_a, linux_dnd);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_notification_settings_urls_parse_as_valid_nsurl() {
        use objc2::{
            msg_send,
            rc::Retained,
            runtime::{AnyClass, AnyObject},
        };
        use std::ffi::CString;

        for raw in MACOS_NOTIFICATION_SETTINGS_URLS {
            let c_url = CString::new(raw).expect("valid cstr");
            unsafe {
                let ns_str_cls = AnyClass::get(c"NSString").expect("NSString");
                let ns_url_cls = AnyClass::get(c"NSURL").expect("NSURL");
                let ns_str: Option<Retained<AnyObject>> =
                    msg_send![ns_str_cls, stringWithUTF8String: c_url.as_ptr()];
                let ns_str = ns_str.expect("NSString from URL");
                let ns_url: Option<Retained<AnyObject>> =
                    msg_send![ns_url_cls, URLWithString: &*ns_str];
                assert!(
                    ns_url.is_some(),
                    "macOS notification settings URL must parse as NSURL: {raw}"
                );
            }
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_dock_badge_formatting_sequence_ordering_and_test_guard() {
        assert_eq!(macos_badge::format_badge_count_label(0), None);
        assert_eq!(
            macos_badge::format_badge_count_label(1),
            Some("1".to_string())
        );
        assert_eq!(
            macos_badge::format_badge_count_label(42),
            Some("42".to_string())
        );
        assert_eq!(
            macos_badge::format_badge_count_label(9999),
            Some("9999".to_string())
        );
        assert_eq!(
            macos_badge::format_badge_count_label(12_345),
            Some("9999".to_string())
        );

        let s1 = macos_badge::next_sync_seq();
        assert!(macos_badge::is_latest_seq(s1));
        let s2 = macos_badge::next_sync_seq();
        assert!(!macos_badge::is_latest_seq(s1));
        assert!(macos_badge::is_latest_seq(s2));

        // Safe no-op in unit tests where `NSApp` is uninitialized (must not panic or initialize AppKit).
        macos_badge::apply_on_main_thread(5, s2, true);
        macos_badge::apply_on_main_thread(0, s1, false);
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn macos_sandbox_data_migration_copies_missing_files_refuses_symlinks_and_is_idempotent() {
        let root = std::env::temp_dir().join(format!(
            "oarchat-nshm-sandbox-mig-{}-{}",
            std::process::id(),
            uuid::Uuid::new_v4().simple()
        ));
        let src = root.join("sandbox");
        let dst = root.join("unsandboxed");
        std::fs::create_dir_all(src.join("updates")).expect("create src updates dir");
        std::fs::write(src.join("oarchat_nsh.sqlite"), b"sqlite-db").expect("write db");
        std::fs::write(src.join("oarchat_nsh.sqlite-wal"), b"wal-bytes").expect("write wal");
        std::fs::write(
            src.join("storage.json"),
            br#"{"oarchat.locale":"zh-CN","oarchat.endpoint_region":"cn"}"#,
        )
        .expect("write storage.json");
        std::fs::write(src.join("storage.log"), b"log-entry\n").expect("write storage.log");
        std::fs::write(
            src.join("updates").join("oarchat-updater.json"),
            br#"{"auto_download":true,"channel":"stable"}"#,
        )
        .expect("write updater prefs");

        // 1. First migration copies SQLite + WAL + storage.json + storage.log + updater prefs.
        let count = migrate_sandbox_data_files(&src, &dst);
        assert_eq!(count, 5);
        assert_eq!(
            std::fs::read(dst.join("oarchat_nsh.sqlite")).expect("dst db"),
            b"sqlite-db"
        );
        assert_eq!(
            std::fs::read(dst.join("oarchat_nsh.sqlite-wal")).expect("dst wal"),
            b"wal-bytes"
        );
        assert_eq!(
            std::fs::read(dst.join("storage.json")).expect("dst storage.json"),
            br#"{"oarchat.locale":"zh-CN","oarchat.endpoint_region":"cn"}"#
        );
        assert_eq!(
            std::fs::read(dst.join("storage.log")).expect("dst storage.log"),
            b"log-entry\n"
        );
        assert_eq!(
            std::fs::read(dst.join("updates").join("oarchat-updater.json")).expect("dst prefs"),
            br#"{"auto_download":true,"channel":"stable"}"#
        );

        // 2. Second run is strictly idempotent and never overwrites newer destination files.
        std::fs::write(dst.join("oarchat_nsh.sqlite"), b"newer-db").expect("overwrite dst");
        assert_eq!(migrate_sandbox_data_files(&src, &dst), 0);
        assert_eq!(
            std::fs::read(dst.join("oarchat_nsh.sqlite")).expect("dst kept newer"),
            b"newer-db"
        );

        // 3. Symlinked source files are strictly refused.
        #[cfg(unix)]
        {
            let sym_src = root.join("sym-src");
            let sym_dst = root.join("sym-dst");
            let secret = root.join("outside-secret");
            std::fs::create_dir_all(&sym_src).expect("create sym_src");
            std::fs::write(&secret, b"do-not-copy").expect("write secret");
            std::os::unix::fs::symlink(&secret, sym_src.join("oarchat_nsh.sqlite"))
                .expect("symlink db");
            assert_eq!(migrate_sandbox_data_files(&sym_src, &sym_dst), 0);
            assert!(!sym_dst.join("oarchat_nsh.sqlite").exists());
        }

        // 3b. `storage.log` is migrated even when `storage.json` is absent, and `-shm` is omitted.
        let log_only_src = root.join("log-only-src");
        let log_only_dst = root.join("log-only-dst");
        std::fs::create_dir_all(&log_only_src).expect("create log_only_src");
        std::fs::write(log_only_src.join("storage.log"), b"only-log-bytes").expect("write log");
        std::fs::write(log_only_src.join("oarchat_nsh.sqlite"), b"db2").expect("write db2");
        std::fs::write(log_only_src.join("oarchat_nsh.sqlite-shm"), b"shm-skip")
            .expect("write shm");
        assert_eq!(migrate_sandbox_data_files(&log_only_src, &log_only_dst), 2);
        assert_eq!(
            std::fs::read(log_only_dst.join("storage.log")).expect("dst log"),
            b"only-log-bytes"
        );
        assert!(
            !log_only_dst.join("oarchat_nsh.sqlite-shm").exists(),
            "SQLite -shm sidecar must be omitted during sandbox migration"
        );

        // 4. Developer ID builds MUST NOT enable `com.apple.security.app-sandbox` in oarchat-nshm/Cargo.toml
        //    because macOS App Sandbox blocks `nsh-updater` in-place replacement in `/Applications`.
        let manifest = include_str!("../Cargo.toml");
        assert!(
            !manifest.contains("\"com.apple.security.app-sandbox\" = true"),
            "oarchat-nshm/Cargo.toml must not enable com.apple.security.app-sandbox on Developer ID builds"
        );
        assert!(
            !manifest.contains("app_sandbox = true"),
            "oarchat-nshm/Cargo.toml must not set app_sandbox = true on Developer ID builds"
        );

        let _ = std::fs::remove_dir_all(&root);
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn macos_sandbox_migration_merges_emoji_memory_and_missing_prefs_into_existing_storage() {
        let root = std::env::temp_dir().join(format!(
            "oarchat-nshm-sandbox-merge-{}-{}",
            std::process::id(),
            uuid::Uuid::new_v4().simple()
        ));
        let src = root.join("sandbox");
        let dst = root.join("unsandboxed");
        std::fs::create_dir_all(&src).expect("create src");
        std::fs::create_dir_all(&dst).expect("create dst");

        let emoji_key = "oarchat.pref.emoji_memory.9350afbb-e4e8-491d-b8f9-86b6adbfd743";
        let src_storage = serde_json::json!({
            "nsh.window:main": "{\"mode\":\"normal\"}",
            "oarchat.pref.theme": "dark",
            "oarchat.pref.notebook_auto_lock_mins": "15",
            emoji_key: r#"{"v":1,"skin_tone":"🏽","items":[{"emoji":"👌","count":25,"last_used_ms":1000},{"emoji":"🥱","count":1,"last_used_ms":900}]}"#,
        });
        let dst_storage = serde_json::json!({
            "nsh.window:main": "{\"mode\":\"maximized\"}",
            "oarchat.pref.theme": "light",
            emoji_key: r#"{"v":1,"skin_tone":"","items":[{"emoji":"👌","count":3,"last_used_ms":2000}]}"#,
        });
        std::fs::write(
            src.join("storage.json"),
            serde_json::to_vec(&src_storage).unwrap(),
        )
        .unwrap();
        std::fs::write(
            dst.join("storage.json"),
            serde_json::to_vec(&dst_storage).unwrap(),
        )
        .unwrap();
        // Simulate an uncompacted `storage.log` update in `dst` (`👌` bumped to count 4 at ts=3000).
        let log_line = serde_json::to_string(&(
            "set",
            emoji_key,
            r#"{"v":1,"skin_tone":"","items":[{"emoji":"👌","count":4,"last_used_ms":3000}]}"#,
        ))
        .unwrap();
        std::fs::write(dst.join("storage.log"), format!("{log_line}\n")).unwrap();

        let merged = migrate_sandbox_data_files(&src, &dst);
        assert_eq!(
            merged, 2,
            "must merge emoji_memory + missing notebook_auto_lock_mins"
        );
        assert!(
            !dst.join("storage.log").exists(),
            "replayed dst storage.log must be removed after atomic compaction"
        );

        let result: std::collections::BTreeMap<String, String> =
            serde_json::from_slice(&std::fs::read(dst.join("storage.json")).unwrap()).unwrap();
        // Existing dst preferences & window bounds are preserved.
        assert_eq!(
            result.get("oarchat.pref.theme").map(String::as_str),
            Some("light")
        );
        assert_eq!(
            result.get("nsh.window:main").map(String::as_str),
            Some("{\"mode\":\"maximized\"}")
        );
        // Missing sandbox pref is restored.
        assert_eq!(
            result
                .get("oarchat.pref.notebook_auto_lock_mins")
                .map(String::as_str),
            Some("15")
        );
        assert_eq!(
            result
                .get(SANDBOX_STORAGE_MERGED_MARKER_KEY)
                .map(String::as_str),
            Some("1")
        );
        // Emoji memory keeps sandbox's 👌 count=25 + 🥱 + skin_tone AND dst's newer ts=3000.
        let em: SandboxEmojiMemory =
            serde_json::from_str(result.get(emoji_key).expect("merged emoji_memory")).unwrap();
        assert_eq!(em.skin_tone, "🏽");
        assert_eq!(em.items.len(), 2);
        let ok = em.items.iter().find(|i| i.emoji == "👌").expect("👌 kept");
        assert_eq!(ok.count, 25);
        assert_eq!(ok.last_used_ms, 3000);
        let yawn = em
            .items
            .iter()
            .find(|i| i.emoji == "🥱")
            .expect("🥱 restored");
        assert_eq!(yawn.count, 1);
        assert_eq!(yawn.last_used_ms, 900);

        // Second run is a strict no-op (one-time marker prevents re-merging or resurrecting).
        assert_eq!(migrate_sandbox_data_files(&src, &dst), 0);

        let _ = std::fs::remove_dir_all(&root);
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn macos_sandbox_migration_persists_marker_when_zero_keys_merged_and_prevents_resurrection() {
        let root = std::env::temp_dir().join(format!(
            "oarchat-nshm-sandbox-zero-merge-{}-{}",
            std::process::id(),
            uuid::Uuid::new_v4().simple()
        ));
        let src = root.join("sandbox");
        let dst = root.join("unsandboxed");
        std::fs::create_dir_all(&src).expect("create src");
        std::fs::create_dir_all(&dst).expect("create dst");

        // Destination already overrides the only preference present in the legacy sandbox.
        let src_storage = serde_json::json!({
            "oarchat.pref.theme": "dark",
        });
        let dst_storage = serde_json::json!({
            "oarchat.pref.theme": "light",
        });
        std::fs::write(
            src.join("storage.json"),
            serde_json::to_vec(&src_storage).unwrap(),
        )
        .unwrap();
        std::fs::write(
            dst.join("storage.json"),
            serde_json::to_vec(&dst_storage).unwrap(),
        )
        .unwrap();

        // First run merges 0 keys, but MUST still persist the one-time marker.
        assert_eq!(migrate_sandbox_data_files(&src, &dst), 0);
        let mut after_first: std::collections::BTreeMap<String, String> =
            serde_json::from_slice(&std::fs::read(dst.join("storage.json")).unwrap()).unwrap();
        assert_eq!(
            after_first.get("oarchat.pref.theme").map(String::as_str),
            Some("light")
        );
        assert_eq!(
            after_first
                .get(SANDBOX_STORAGE_MERGED_MARKER_KEY)
                .map(String::as_str),
            Some("1"),
            "marker must be written even when 0 keys were merged"
        );

        // User later resets `oarchat.pref.theme` to default via `remove_item`: next cold start
        // must NOT resurrect the stale sandbox value.
        after_first.remove("oarchat.pref.theme");
        std::fs::write(
            dst.join("storage.json"),
            serde_json::to_vec(&after_first).unwrap(),
        )
        .unwrap();
        assert_eq!(migrate_sandbox_data_files(&src, &dst), 0);
        let after_reset: std::collections::BTreeMap<String, String> =
            serde_json::from_slice(&std::fs::read(dst.join("storage.json")).unwrap()).unwrap();
        assert!(
            !after_reset.contains_key("oarchat.pref.theme"),
            "stale sandbox pref must not be resurrected after user reset"
        );

        let _ = std::fs::remove_dir_all(&root);
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn macos_sandbox_migration_preserves_skin_tone_reset_timestamp_and_raw_copy_sidecar() {
        let root = std::env::temp_dir().join(format!(
            "oarchat-nshm-sandbox-tone-reset-{}-{}",
            std::process::id(),
            uuid::Uuid::new_v4().simple()
        ));
        let src = root.join("sandbox");
        let dst_merge = root.join("unsandboxed_merge");
        let dst_fresh = root.join("unsandboxed_fresh");
        std::fs::create_dir_all(&src).expect("create src");
        std::fs::create_dir_all(&dst_merge).expect("create dst_merge");
        std::fs::create_dir_all(&dst_fresh).expect("create dst_fresh");

        let emoji_key = "oarchat.pref.emoji_memory.11111111-2222-3333-4444-555555555555";
        let src_storage = serde_json::json!({
            "oarchat.pref.theme": "dark",
            emoji_key: serde_json::json!({
                "v": 1,
                "skin_tone": "🏽",
                "skin_tone_updated_ms": 1000,
                "items": [{ "emoji": "🥱", "count": 2, "last_used_ms": 1000 }]
            }).to_string(),
        });
        std::fs::write(
            src.join("storage.json"),
            serde_json::to_vec(&src_storage).unwrap(),
        )
        .unwrap();

        // Case 1: dst explicitly reset skin_tone to "" at ts=5000 while merging new item 🥱 from src.
        let dst_merge_storage = serde_json::json!({
            emoji_key: serde_json::json!({
                "v": 1,
                "skin_tone": "",
                "skin_tone_updated_ms": 5000,
                "items": [{ "emoji": "👌", "count": 3, "last_used_ms": 4000 }]
            }).to_string(),
        });
        std::fs::write(
            dst_merge.join("storage.json"),
            serde_json::to_vec(&dst_merge_storage).unwrap(),
        )
        .unwrap();
        assert_eq!(migrate_sandbox_data_files(&src, &dst_merge), 2);
        let merged_map: std::collections::BTreeMap<String, String> =
            serde_json::from_slice(&std::fs::read(dst_merge.join("storage.json")).unwrap())
                .unwrap();
        let em: SandboxEmojiMemory =
            serde_json::from_str(merged_map.get(emoji_key).expect("merged emoji")).unwrap();
        assert_eq!(
            em.skin_tone, "",
            "intentional reset to default yellow must win"
        );
        assert_eq!(
            em.skin_tone_updated_ms, 5000,
            "skin_tone_updated_ms must be preserved when items merge"
        );
        assert_eq!(em.items.len(), 2);

        // Case 2: Launch 1 raw copy into fresh dir creates sidecar so Launch 2 never resurrects
        // keys removed or skin tone reset during Launch 1.
        assert_eq!(migrate_sandbox_data_files(&src, &dst_fresh), 1);
        assert!(dst_fresh.join(SANDBOX_STORAGE_MIGRATED_SIDECAR).exists());
        let mut launch1_map: std::collections::BTreeMap<String, String> =
            serde_json::from_slice(&std::fs::read(dst_fresh.join("storage.json")).unwrap())
                .unwrap();
        launch1_map.remove("oarchat.pref.theme");
        launch1_map.insert(
            emoji_key.to_string(),
            serde_json::json!({
                "v": 1,
                "skin_tone": "",
                "skin_tone_updated_ms": 9000,
                "items": [{ "emoji": "🥱", "count": 2, "last_used_ms": 1000 }]
            })
            .to_string(),
        );
        std::fs::write(
            dst_fresh.join("storage.json"),
            serde_json::to_vec(&launch1_map).unwrap(),
        )
        .unwrap();
        assert_eq!(migrate_sandbox_data_files(&src, &dst_fresh), 0);
        let launch2_map: std::collections::BTreeMap<String, String> =
            serde_json::from_slice(&std::fs::read(dst_fresh.join("storage.json")).unwrap())
                .unwrap();
        assert!(!launch2_map.contains_key("oarchat.pref.theme"));
        let em2: SandboxEmojiMemory =
            serde_json::from_str(launch2_map.get(emoji_key).expect("emoji kept")).unwrap();
        assert_eq!(em2.skin_tone, "");
        assert_eq!(em2.skin_tone_updated_ms, 9000);

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn ios_nav_pop_guard_blocks_popping_during_active_or_dismissing_modal_sheets() {
        assert_eq!(
            evaluate_ios_nav_pop_guard(false, false, false, false, false),
            None
        );
        for blocked in [
            evaluate_ios_nav_pop_guard(true, false, false, false, false),
            evaluate_ios_nav_pop_guard(false, true, false, false, false),
            evaluate_ios_nav_pop_guard(false, false, true, false, false),
            evaluate_ios_nav_pop_guard(false, false, false, true, false),
            evaluate_ios_nav_pop_guard(false, false, false, false, true),
        ] {
            assert_eq!(blocked, Some(NativeNavPopOutcome::InFlight));
        }
    }
}
