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

#[cfg(target_os = "ios")]
mod ios_picker {
    use super::NativePickedMedia;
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
    use std::sync::{Arc, Mutex};

    #[link(name = "PhotosUI", kind = "framework")]
    unsafe extern "C" {}

    type DoneCallback =
        Arc<Mutex<Option<Box<dyn FnOnce(Option<Vec<NativePickedMedia>>) + Send + 'static>>>>;

    thread_local! {
        static SHOWN_PICKERS: RefCell<Vec<Retained<MediaPickerDelegate>>> =
            const { RefCell::new(Vec::new()) };
    }

    struct DelegateIvars {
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

    fn compose_filename(suggested: &str, temp_path: &str, is_video: bool) -> String {
        let temp_name = Path::new(temp_path)
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("");
        let temp_ext = Path::new(temp_path)
            .extension()
            .and_then(|s| s.to_str())
            .map(str::trim)
            .filter(|e| !e.is_empty());
        let cleaned = suggested.trim();
        if !cleaned.is_empty() {
            let has_ext = Path::new(cleaned)
                .extension()
                .and_then(|s| s.to_str())
                .is_some_and(|e| !e.trim().is_empty());
            if has_ext {
                return cleaned.to_string();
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
            return temp_name.to_string();
        }
        if is_video {
            "video.mov".to_string()
        } else {
            "photo.jpg".to_string()
        }
    }

    fn default_mime_for(path: &str, is_video: bool) -> String {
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

        for index in 0..count {
            let result: Option<Retained<AnyObject>> =
                unsafe { msg_send![results, objectAtIndex: index] };
            let Some(result) = result else {
                complete_slot(&state, index, None);
                continue;
            };
            let provider: Option<Retained<AnyObject>> =
                unsafe { msg_send![&*result, itemProvider] };
            let Some(provider) = provider else {
                complete_slot(&state, index, None);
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
                complete_slot(&state, index, None);
                continue;
            };

            let is_video = is_movie.as_bool();
            let slot_state = state.clone();
            let called = Arc::new(Mutex::new(false));
            let handler = RcBlock::new(move |url: *mut AnyObject, _err: *mut AnyObject| {
                {
                    let mut guard = called.lock().unwrap_or_else(|e| e.into_inner());
                    if *guard {
                        return;
                    }
                    *guard = true;
                }
                let picked = unsafe { url.as_ref() }.and_then(|url_obj| {
                    let path_obj: Option<Retained<AnyObject>> = unsafe { msg_send![url_obj, path] };
                    let path = path_obj
                        .as_deref()
                        .and_then(|o| unsafe { nsstring_to_rust(o) })?;
                    let meta = std::fs::metadata(&path).ok()?;
                    let name = compose_filename(&suggested, &path, is_video);
                    if meta.len() > max_bytes {
                        return Some(NativePickedMedia::TooLarge {
                            name,
                            size: meta.len(),
                        });
                    }
                    let bytes = std::fs::read(&path).ok()?;
                    let mime = default_mime_for(&path, is_video);
                    Some(NativePickedMedia::Read { name, mime, bytes })
                });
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
            let this: *const Self = self;
            SHOWN_PICKERS.with_borrow_mut(|shown| shown.retain(|d| !std::ptr::eq(&**d, this)));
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

            let delegate = MediaPickerDelegate::alloc(mtm).set_ivars(DelegateIvars {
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
