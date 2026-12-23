//! Pure Rust native Photos & Videos library picker for iOS (`PHPickerViewController`).
//!
//! NSH's built-in `pick_images` configures `[PHPickerFilter imagesFilter]`, which hides
//! all videos in the iOS Photo Library. This module presents `PHPickerViewController`
//! with `[PHPickerFilter anyFilterMatchingSubfilters:@[imagesFilter, videosFilter]]` so
//! iOS users can select both photos and videos in one native sheet without requiring
//! Photo Library access permission.

#[derive(Debug, Clone)]
pub enum NativePickedMedia {
    Read {
        name: String,
        mime: String,
        bytes: Vec<u8>,
    },
    TooLarge {
        name: String,
        size: u64,
    },
}

/// Presents a native combined Photos & Videos picker when supported by the platform
/// (currently iOS via `PHPickerViewController`).
///
/// Calls `on_done(Some(items))` when the native picker ran (empty vec if cancelled),
/// or `on_done(None)` when the platform does not provide this picker and the caller
/// should fall back to `nsh_core::prelude::pick_files`.
pub fn pick_native_media<F>(limit: u32, max_bytes: u64, on_done: F)
where
    F: FnOnce(Option<Vec<NativePickedMedia>>) + Send + 'static,
{
    #[cfg(target_os = "ios")]
    {
        let clamped_limit = limit.clamp(1, 100);
        let cb =
            std::sync::Arc::new(std::sync::Mutex::new(Some(Box::new(on_done)
                as Box<dyn FnOnce(Option<Vec<NativePickedMedia>>) + Send + 'static>)));
        dispatch2::DispatchQueue::main().exec_async(move || {
            ios_picker::present_photos_and_videos_picker(clamped_limit, max_bytes, cb);
        });
    }
    #[cfg(not(target_os = "ios"))]
    {
        let _ = (limit, max_bytes);
        on_done(None);
    }
}

#[cfg(any(target_os = "ios", test))]
mod media_helpers {
    use super::NativePickedMedia;
    use std::io::Read as _;
    use std::path::Path;
    use std::sync::Mutex;

    /// Total in-memory budget across all files loaded concurrently in one native
    /// media picker batch so multi-select stays safely below iOS Jetsam limits.
    pub(crate) const MAX_BATCH_MEMORY_BYTES: u64 = 128 * 1024 * 1024;
    const MAX_FILENAME_CHARS: usize = 200;

    fn sanitize_filename_component(raw: &str) -> String {
        let no_ctrl: String = raw.chars().filter(|c| !c.is_control()).collect();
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

    fn sanitize_extension(raw: &str) -> Option<&str> {
        let trimmed = raw.trim();
        if !trimmed.is_empty()
            && trimmed.len() <= 16
            && trimmed.bytes().all(|b| b.is_ascii_alphanumeric())
        {
            Some(trimmed)
        } else {
            None
        }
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
            "jpg" | "jpeg" => "image/jpeg".into(),
            "png" => "image/png".into(),
            "gif" => "image/gif".into(),
            "webp" => "image/webp".into(),
            "heic" => "image/heic".into(),
            "heif" => "image/heif".into(),
            _ if is_video => "video/quicktime".into(),
            _ => "image/jpeg".into(),
        }
    }

    /// Thread-safe cumulative byte budget shared across concurrent picker reads.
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

        /// Reserves `meta_len` up front and returns the bounded per-read limit
        /// (`min(max_file_bytes, remaining_total)`), or `None` if either limit is exceeded.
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

        /// Reconciles the reservation after a bounded read completes.
        /// Returns `true` if `actual_len` fits within the batch cap, or `false` if exceeded
        /// (in which case the reservation is fully released).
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

    /// Reads `path` strictly bounded by both `max_file_bytes` and `budget` using
    /// `.take(read_cap + 1)` so neither TOCTOU growth nor multi-file selection can
    /// exhaust memory.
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
        let read_res = file
            .by_ref()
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

#[cfg(target_os = "ios")]
mod ios_picker {
    use super::NativePickedMedia;
    use super::media_helpers::{
        BatchMemoryBudget, MAX_BATCH_MEMORY_BYTES, compose_filename, default_mime_for,
        read_picked_file_bounded,
    };
    use crate::share::{apple_helpers, ios_impl};
    use block2::RcBlock;
    use objc2::{
        DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send,
        rc::{Allocated, Retained},
        runtime::{AnyClass, AnyObject, Bool, NSObject, NSObjectProtocol},
    };
    use std::cell::RefCell;
    use std::ffi::CStr;
    use std::path::Path;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::{Arc, Mutex};

    #[link(name = "PhotosUI", kind = "framework")]
    unsafe extern "C" {}

    type DoneCallback =
        Arc<Mutex<Option<Box<dyn FnOnce(Option<Vec<NativePickedMedia>>) + Send + 'static>>>>;

    static NEXT_PICKER_ID: AtomicU64 = AtomicU64::new(1);

    thread_local! {
        static SHOWN_PICKERS: RefCell<Vec<Retained<MediaPickerDelegate>>> =
            const { RefCell::new(Vec::new()) };
    }

    struct DelegateIvars {
        id: u64,
        max_bytes: u64,
        on_done: DoneCallback,
    }

    fn finish_once(cb: &DoneCallback, result: Option<Vec<NativePickedMedia>>) {
        if let Some(done) = cb.lock().unwrap_or_else(|e| e.into_inner()).take() {
            done(result);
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

    fn failed_placeholder_item(
        suggested: &str,
        temp_path: &str,
        is_video: bool,
    ) -> NativePickedMedia {
        let name = compose_filename(suggested, temp_path, is_video);
        let mime = default_mime_for(&name, is_video);
        NativePickedMedia::Read {
            name,
            mime,
            bytes: Vec::new(),
        }
    }

    struct ReadingState {
        items: Vec<Option<NativePickedMedia>>,
        left: usize,
        on_done: DoneCallback,
    }

    fn read_results(results: &AnyObject, max_bytes: u64, on_done: DoneCallback) {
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

        let state = Arc::new(Mutex::new(ReadingState {
            items: vec![None; count],
            left: count,
            on_done: on_done.clone(),
        }));
        let budget = Arc::new(BatchMemoryBudget::new(MAX_BATCH_MEMORY_BYTES));

        for index in 0..count {
            let result: Option<Retained<AnyObject>> =
                unsafe { msg_send![results, objectAtIndex: index] };
            let Some(result) = result else {
                complete_slot(&state, index, Some(failed_placeholder_item("", "", false)));
                continue;
            };
            let provider: Option<Retained<AnyObject>> =
                unsafe { msg_send![&*result, itemProvider] };
            let Some(provider) = provider else {
                complete_slot(&state, index, Some(failed_placeholder_item("", "", false)));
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
                eprintln!("[oarchat-nshm] PHPicker item #{index} has no loadable type identifier");
                complete_slot(
                    &state,
                    index,
                    Some(failed_placeholder_item(&suggested, "", is_movie.as_bool())),
                );
                continue;
            };

            let is_video = is_movie.as_bool();
            let slot_state = state.clone();
            let slot_budget = budget.clone();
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
                        Some(failed_placeholder_item(&suggested, "", is_video)),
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
                                match read_picked_file_bounded(
                                    Path::new(&path),
                                    name.clone(),
                                    mime.clone(),
                                    max_bytes,
                                    &slot_budget,
                                ) {
                                    Ok(item) => Some(item),
                                    Err(io_err) => {
                                        eprintln!(
                                            "[oarchat-nshm] PHPicker failed to read temporary file for item #{index}: {io_err}"
                                        );
                                        Some(NativePickedMedia::Read {
                                            name,
                                            mime,
                                            bytes: Vec::new(),
                                        })
                                    }
                                }
                            }
                            None => {
                                eprintln!(
                                    "[oarchat-nshm] PHPicker item #{index} returned NSURL without file path"
                                );
                                Some(failed_placeholder_item(&suggested, "", is_video))
                            }
                        }
                    }
                    None => {
                        eprintln!(
                            "[oarchat-nshm] PHPicker item #{index} returned nil URL without error"
                        );
                        Some(failed_placeholder_item(&suggested, "", is_video))
                    }
                };
                complete_slot(&slot_state, index, picked);
            });
            let _: Option<Retained<AnyObject>> = unsafe {
                msg_send![
                    &*provider,
                    loadFileRepresentationForTypeIdentifier: &*target_uti,
                    completionHandler: &*handler
                ]
            };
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
            fn did_finish(&self, picker: &AnyObject, results: &AnyObject) {
                let nil_completion: *const AnyObject = std::ptr::null();
                let _: () = unsafe {
                    msg_send![
                        picker,
                        dismissViewControllerAnimated: Bool::YES,
                        completion: nil_completion
                    ]
                };
                let ivars = self.ivars();
                read_results(results, ivars.max_bytes, ivars.on_done.clone());
                self.forget();
            }

            #[unsafe(method(presentationControllerDidDismiss:))]
            fn did_dismiss(&self, _controller: &AnyObject) {
                finish_once(&self.ivars().on_done, Some(Vec::new()));
                self.forget();
            }
        }
    );

    impl MediaPickerDelegate {
        fn forget(&self) {
            // Defer removing the sole strong reference onto the next main-queue turn so
            // `MediaPickerDelegate` is never dropped while its `&self` ObjC callback frame
            // is still executing.
            let id = self.ivars().id;
            dispatch2::DispatchQueue::main().exec_async(move || {
                SHOWN_PICKERS.with_borrow_mut(|shown| shown.retain(|d| d.ivars().id != id));
            });
        }
    }

    pub(super) fn present_photos_and_videos_picker(
        limit: u32,
        max_bytes: u64,
        on_done: DoneCallback,
    ) {
        let Some(mtm) = MainThreadMarker::new() else {
            finish_once(&on_done, None);
            return;
        };
        let (Some(config_cls), Some(filter_cls), Some(picker_cls), Some(arr_cls), Some(top_vc)) = (
            AnyClass::get(c"PHPickerConfiguration"),
            AnyClass::get(c"PHPickerFilter"),
            AnyClass::get(c"PHPickerViewController"),
            AnyClass::get(c"NSMutableArray"),
            unsafe { ios_impl::top_presented_vc() },
        ) else {
            finish_once(&on_done, None);
            return;
        };

        unsafe {
            // If `top_vc` is already presenting another modal (e.g. one mid-dismissal),
            // UIKit silently rejects `presentViewController:` and neither delegate method
            // will ever fire. Bail out cleanly before retaining the delegate.
            let existing_presented: Option<Retained<AnyObject>> =
                msg_send![&*top_vc, presentedViewController];
            let being_dismissed: Bool = msg_send![&*top_vc, isBeingDismissed];
            if existing_presented.is_some() || being_dismissed.as_bool() {
                finish_once(&on_done, None);
                return;
            }

            let config: Retained<AnyObject> = msg_send![config_cls, new];
            let _: () = msg_send![&*config, setSelectionLimit: limit as isize];
            let img_filter: Retained<AnyObject> = msg_send![filter_cls, imagesFilter];
            let vid_filter: Retained<AnyObject> = msg_send![filter_cls, videosFilter];
            let subfilters: Retained<AnyObject> = msg_send![arr_cls, arrayWithCapacity: 2usize];
            let _: () = msg_send![&*subfilters, addObject: &*img_filter];
            let _: () = msg_send![&*subfilters, addObject: &*vid_filter];
            let combined: Retained<AnyObject> =
                msg_send![filter_cls, anyFilterMatchingSubfilters: &*subfilters];
            let _: () = msg_send![&*config, setFilter: &*combined];
            // PHPickerConfigurationAssetRepresentationModeCompatible = 2:
            // delivers browser/cross-platform compatible JPEG for HEIC photos and H.264 MP4/MOV for videos.
            let _: () = msg_send![&*config, setPreferredAssetRepresentationMode: 2isize];
            if limit > 1 {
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
                finish_once(&on_done, None);
                return;
            };

            let id = NEXT_PICKER_ID.fetch_add(1, Ordering::Relaxed);
            let delegate = MediaPickerDelegate::alloc(mtm).set_ivars(DelegateIvars {
                id,
                max_bytes,
                on_done: on_done.clone(),
            });
            let delegate: Retained<MediaPickerDelegate> = msg_send![super(delegate), init];
            let _: () = msg_send![&*picker, setDelegate: &*delegate];
            let sheet: Option<Retained<AnyObject>> = msg_send![&*picker, presentationController];
            if let Some(sheet) = sheet {
                let _: () = msg_send![&*sheet, setDelegate: &*delegate];
            }

            SHOWN_PICKERS.with_borrow_mut(|shown| shown.push(delegate));
            let nil_completion: *const AnyObject = std::ptr::null();
            let _: () = msg_send![
                &*top_vc,
                presentViewController: &*picker,
                animated: Bool::YES,
                completion: nil_completion
            ];
        }
    }
}

#[cfg(test)]
mod tests {
    use super::NativePickedMedia;
    use super::media_helpers::{
        BatchMemoryBudget, MAX_BATCH_MEMORY_BYTES, compose_filename, default_mime_for,
        read_picked_file_bounded,
    };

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
        assert_eq!(default_mime_for("clip.mp4", true), "video/mp4");
        assert_eq!(default_mime_for("photo.heic", false), "image/heic");
        const { assert!(MAX_BATCH_MEMORY_BYTES >= 64 * 1024 * 1024) };
        for candidate in [
            compose_filename("../../etc/passwd", "/tmp/a.jpg", false),
            compose_filename("a\\b\\..\\c\0d.png", "/tmp/a.png", false),
            compose_filename("../..", "../../evil", false),
        ] {
            assert!(!candidate.contains('/'));
            assert!(!candidate.contains('\\'));
            assert!(!candidate.contains(".."));
            assert!(!candidate.chars().any(char::is_control));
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
        // Per-file cap (80) rejects f3 (90 bytes) immediately without consuming batch budget.
        let r3 =
            read_picked_file_bounded(&f3, "three.bin".into(), "image/jpeg".into(), 80, &budget)
                .expect("f3 result");
        assert!(matches!(r3, NativePickedMedia::TooLarge { size: 90, .. }));

        // First 60-byte file succeeds (60/100 used).
        let r1 = read_picked_file_bounded(&f1, "one.bin".into(), "image/jpeg".into(), 80, &budget)
            .expect("f1 result");
        assert!(matches!(r1, NativePickedMedia::Read { ref bytes, .. } if bytes.len() == 60));

        // Second 60-byte file fits per-file cap (80) but exceeds cumulative batch cap (60 + 60 > 100).
        let r2 = read_picked_file_bounded(&f2, "two.bin".into(), "image/jpeg".into(), 80, &budget)
            .expect("f2 result");
        assert!(matches!(r2, NativePickedMedia::TooLarge { size: 60, .. }));

        let _ = std::fs::remove_dir_all(&dir);
    }
}
