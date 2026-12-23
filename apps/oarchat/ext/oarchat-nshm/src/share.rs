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

use std::path::PathBuf;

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
    /// Platform has no native share sheet or Photos library API; caller should fall back gracefully.
    Unavailable,
    /// Native operation attempted but failed with a diagnostic error.
    Failed(String),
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
        dispatch2::DispatchQueue::main().exec_async(move || {
            on_done(ios_impl::present_share_sheet(&path));
        });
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
        std::thread::spawn(move || {
            on_done(android_impl::copy_image_to_clipboard(&path));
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
        dispatch2::DispatchQueue::main().exec_async(move || {
            on_done(ios_impl::present_document_export_picker(&path));
        });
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
}

#[cfg(target_os = "ios")]
pub(crate) mod ios_impl {
    use super::{NativeShareResult, apple_helpers};
    use block2::RcBlock;
    use objc2::{
        msg_send,
        rc::{Allocated, Retained},
        runtime::{AnyClass, AnyObject, Bool},
    };
    use objc2_core_foundation::{CGPoint, CGRect, CGSize};
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex};

    #[link(name = "Photos", kind = "framework")]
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

    pub(crate) unsafe fn top_presented_vc() -> Option<Retained<AnyObject>> {
        let win = unsafe { active_window() }?;
        let root: Option<Retained<AnyObject>> = unsafe { msg_send![&*win, rootViewController] };
        let mut top = root?;
        for _ in 0..16 {
            let presented: Option<Retained<AnyObject>> =
                unsafe { msg_send![&*top, presentedViewController] };
            let Some(next) = presented else {
                break;
            };
            let dismissing: Bool = unsafe { msg_send![&*next, isBeingDismissed] };
            if dismissing.as_bool() {
                break;
            }
            top = next;
        }
        Some(top)
    }

    pub(super) fn present_share_sheet(path: &Path) -> NativeShareResult {
        if !path.exists() {
            return NativeShareResult::Failed("share file missing on disk".into());
        }
        let Some(top_vc) = (unsafe { top_presented_vc() }) else {
            return NativeShareResult::Unavailable;
        };
        let Some(url) = (unsafe { apple_helpers::nsurl_file_url(path) }) else {
            return NativeShareResult::Failed("invalid file URL".into());
        };
        let Some(items) = (unsafe { apple_helpers::nsarray_single(&url) }) else {
            return NativeShareResult::Failed("failed to construct NSArray".into());
        };
        let Some(avc_cls) = AnyClass::get(c"UIActivityViewController") else {
            return NativeShareResult::Unavailable;
        };
        let alloc: Allocated<AnyObject> = unsafe { msg_send![avc_cls, alloc] };
        let null_acts: *const AnyObject = std::ptr::null();
        let avc: Option<Retained<AnyObject>> = unsafe {
            msg_send![alloc, initWithActivityItems: &*items, applicationActivities: null_acts]
        };
        let Some(avc) = avc else {
            return NativeShareResult::Failed("UIActivityViewController init returned nil".into());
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
        NativeShareResult::Presented
    }

    pub(super) fn present_document_export_picker(path: &Path) -> NativeShareResult {
        if !path.exists() {
            return NativeShareResult::Failed("export file missing on disk".into());
        }
        let Some(top_vc) = (unsafe { top_presented_vc() }) else {
            return NativeShareResult::Unavailable;
        };
        let Some(url) = (unsafe { apple_helpers::nsurl_file_url(path) }) else {
            return NativeShareResult::Failed("invalid file URL".into());
        };
        let Some(urls) = (unsafe { apple_helpers::nsarray_single(&url) }) else {
            return NativeShareResult::Failed("failed to construct NSArray".into());
        };
        let Some(picker_cls) = AnyClass::get(c"UIDocumentPickerViewController") else {
            return NativeShareResult::Unavailable;
        };
        let alloc: Allocated<AnyObject> = unsafe { msg_send![picker_cls, alloc] };
        let picker: Option<Retained<AnyObject>> =
            unsafe { msg_send![alloc, initForExportingURLs: &*urls, asCopy: Bool::YES] };
        let Some(picker) = picker else {
            return NativeShareResult::Failed(
                "UIDocumentPickerViewController initForExportingURLs returned nil".into(),
            );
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
        NativeShareResult::Presented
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

        if !path.exists() {
            finish(NativeShareResult::Failed("media file missing".into()));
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
}

#[cfg(target_os = "macos")]
mod macos_impl {
    use super::{NativeShareResult, apple_helpers};
    use objc2::{
        msg_send,
        rc::{Allocated, Retained},
        runtime::{AnyClass, AnyObject},
    };
    use objc2_core_foundation::{CGPoint, CGRect, CGSize};
    use std::cell::RefCell;
    use std::path::Path;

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
}

#[cfg(target_os = "android")]
mod android_impl {
    use super::NativeShareResult;
    use jni::{
        JNIEnv,
        objects::{JClass, JObject, JValue},
    };
    use std::mem::ManuallyDrop;
    use std::path::Path;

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
        let app_ctx = ManuallyDrop::new(unsafe { JObject::from_raw(ctx.context().cast()) });
        let res = f(&mut env, &app_ctx);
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
        let cls_obj = env
            .call_method(
                &loader,
                "loadClass",
                "(Ljava/lang/String;)Ljava/lang/Class;",
                &[JValue::Object(&cls_name)],
            )
            .map_err(|e| e.to_string())?
            .l()
            .map_err(|e| e.to_string())?;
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
    ) -> Result<(), String> {
        use std::io::Read as _;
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
        let cv = env
            .new_object("android/content/ContentValues", "()V", &[])
            .map_err(|e| e.to_string())?;
        let put_str = |env: &mut JNIEnv<'_>, k: &str, v: &str| -> Result<(), String> {
            let jk = env.new_string(k).map_err(|e| e.to_string())?;
            let jv = env.new_string(v).map_err(|e| e.to_string())?;
            env.call_method(
                &cv,
                "put",
                "(Ljava/lang/String;Ljava/lang/String;)V",
                &[JValue::Object(&jk), JValue::Object(&jv)],
            )
            .map_err(|e| e.to_string())?;
            check_jni_exc(env, "ContentValues.put")
        };
        put_str(env, "_display_name", display_name)?;
        put_str(env, "mime_type", eff_mime)?;
        let k_pending = env.new_string("is_pending").map_err(|e| e.to_string())?;
        if use_pending {
            put_str(env, "relative_path", relative_path)?;
            let v_one = env
                .call_static_method(
                    "java/lang/Integer",
                    "valueOf",
                    "(I)Ljava/lang/Integer;",
                    &[JValue::Int(1)],
                )
                .map_err(|e| e.to_string())?
                .l()
                .map_err(|e| e.to_string())?;
            env.call_method(
                &cv,
                "put",
                "(Ljava/lang/String;Ljava/lang/Integer;)V",
                &[JValue::Object(&k_pending), JValue::Object(&v_one)],
            )
            .map_err(|e| e.to_string())?;
            check_jni_exc(env, "ContentValues.put(is_pending=1)")?;
        }

        let collection_uri = env
            .get_static_field(collection_cls, "EXTERNAL_CONTENT_URI", "Landroid/net/Uri;")
            .map_err(|e| e.to_string())?
            .l()
            .map_err(|e| e.to_string())?;

        let item_uri = env
            .call_method(
                &resolver,
                "insert",
                "(Landroid/net/Uri;Landroid/content/ContentValues;)Landroid/net/Uri;",
                &[JValue::Object(&collection_uri), JValue::Object(&cv)],
            )
            .map_err(|e| e.to_string())?
            .l()
            .map_err(|e| e.to_string())?;
        check_jni_exc(env, "MediaStore.insert")?;
        if item_uri.is_null() {
            return Err("MediaStore insert returned null".into());
        }

        let write_and_publish = (|| -> Result<(), String> {
            let out_stream = env
                .call_method(
                    &resolver,
                    "openOutputStream",
                    "(Landroid/net/Uri;)Ljava/io/OutputStream;",
                    &[JValue::Object(&item_uri)],
                )
                .map_err(|e| e.to_string())?
                .l()
                .map_err(|e| e.to_string())?;
            check_jni_exc(env, "openOutputStream")?;
            if out_stream.is_null() {
                return Err("openOutputStream returned null".into());
            }

            const CHUNK_LEN: usize = 64 * 1024;
            let mut buf = vec![0u8; CHUNK_LEN];
            let mut i8_buf = vec![0i8; CHUNK_LEN];
            let jchunk = env
                .new_byte_array(CHUNK_LEN as i32)
                .map_err(|e| e.to_string())?;
            let mut stream_res: Result<(), String> = Ok(());
            loop {
                match file.read(&mut buf) {
                    Ok(0) => break,
                    Ok(n) => {
                        for (dst, &src) in i8_buf[..n].iter_mut().zip(&buf[..n]) {
                            *dst = src as i8;
                        }
                        if let Err(e) = env.set_byte_array_region(&jchunk, 0, &i8_buf[..n]) {
                            stream_res = Err(e.to_string());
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
                            stream_res = Err(e.to_string());
                            break;
                        }
                        if let Err(e) = check_jni_exc(env, "OutputStream.write") {
                            stream_res = Err(e);
                            break;
                        }
                    }
                    Err(e) => {
                        stream_res = Err(format!("read chunk failed: {e}"));
                        break;
                    }
                }
            }
            if stream_res.is_ok() {
                if let Err(e) = env.call_method(&out_stream, "flush", "()V", &[]) {
                    stream_res = Err(e.to_string());
                } else if let Err(e) = check_jni_exc(env, "OutputStream.flush") {
                    stream_res = Err(e);
                }
            }
            let close_res = env
                .call_method(&out_stream, "close", "()V", &[])
                .map_err(|e| e.to_string())
                .and_then(|_| check_jni_exc(env, "OutputStream.close"));
            stream_res?;
            close_res?;

            if use_pending {
                let cv_done = env
                    .new_object("android/content/ContentValues", "()V", &[])
                    .map_err(|e| e.to_string())?;
                let v_zero = env
                    .call_static_method(
                        "java/lang/Integer",
                        "valueOf",
                        "(I)Ljava/lang/Integer;",
                        &[JValue::Int(0)],
                    )
                    .map_err(|e| e.to_string())?
                    .l()
                    .map_err(|e| e.to_string())?;
                env.call_method(
                    &cv_done,
                    "put",
                    "(Ljava/lang/String;Ljava/lang/Integer;)V",
                    &[JValue::Object(&k_pending), JValue::Object(&v_zero)],
                )
                .map_err(|e| e.to_string())?;
                check_jni_exc(env, "ContentValues.put(is_pending=0)")?;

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
                    .map_err(|e| e.to_string())?
                    .i()
                    .map_err(|e| e.to_string())?;
                check_jni_exc(env, "MediaStore.update(is_pending=0)")?;
                if updated <= 0 {
                    return Err("MediaStore publish (is_pending=0) updated 0 rows".into());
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
        mime: &str,
        is_video: bool,
    ) -> NativeShareResult {
        let mut file = match std::fs::File::open(path) {
            Ok(f) => f,
            Err(_) => return NativeShareResult::Failed("failed to open local media file".into()),
        };
        let display_name = path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or(if is_video {
                "oarchat-video.mp4"
            } else {
                "oarchat-image.png"
            })
            .to_string();
        let eff_mime = if mime.trim().is_empty() || mime == "application/octet-stream" {
            if is_video { "video/mp4" } else { "image/png" }
        } else {
            mime
        };
        let collection_cls = if is_video {
            "android/provider/MediaStore$Video$Media"
        } else {
            "android/provider/MediaStore$Images$Media"
        };
        let rel_path = if is_video {
            "Movies/OarChat"
        } else {
            "Pictures/OarChat"
        };

        let res = with_android_ctx(|env, app_ctx| {
            let use_pending = android_sdk_int(env) >= 29;
            stream_into_mediastore(
                env,
                app_ctx,
                &mut file,
                collection_cls,
                &display_name,
                eff_mime,
                rel_path,
                use_pending,
            )
        });

        match res {
            Ok(()) => NativeShareResult::SavedToPhotos,
            Err(e) => NativeShareResult::Failed(e),
        }
    }

    pub(super) fn save_to_public_downloads(
        path: &Path,
        display_name: &str,
        mime: &str,
    ) -> NativeShareResult {
        let mut file = match std::fs::File::open(path) {
            Ok(f) => f,
            Err(_) => {
                return NativeShareResult::Failed("failed to open local download file".into());
            }
        };
        let eff_name = if display_name.trim().is_empty() {
            path.file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("oarchat-file")
        } else {
            display_name
        };
        let eff_mime = if mime.trim().is_empty() {
            "application/octet-stream"
        } else {
            mime
        };

        enum DownloadOutcome {
            Saved,
            FallbackShare,
        }
        let res = with_android_ctx(|env, app_ctx| {
            if android_sdk_int(env) < 29 {
                return Ok(DownloadOutcome::FallbackShare);
            }
            stream_into_mediastore(
                env,
                app_ctx,
                &mut file,
                "android/provider/MediaStore$Downloads",
                eff_name,
                eff_mime,
                "Download/OarChat",
                true,
            )?;
            Ok(DownloadOutcome::Saved)
        });

        match res {
            Ok(DownloadOutcome::Saved) => NativeShareResult::SavedToDownloads,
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
}
