//! Pure Rust macOS `NSTextView` / `NSTextField` / `NshFieldEditor` right-click
//! interceptor for OarChat's Notebook.
//!
//! Security & UX invariants:
//! - Wraps the AppKit `RcBlock` callback in `std::panic::catch_unwind` so a
//!   Rust panic never crosses the Objective-C FFI boundary.
//! - Intercepts ONLY Notebook text inputs that actually bind `.on_context_menu(...)`
//!   (leaving modal form fields like folder name, search bars, and password
//!   fields with native macOS Copy/Paste/Emoji menus).
//! - Forwards BOTH `RightMouseDown` and `Control+LeftMouseDown` to `NshView`'s
//!   `rightMouseDown:` so Control-Click works reliably on macOS trackpads.
//! - Tags captured native selections with `field_id` so a snapshot from one
//!   input cannot leak into another field.

use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NativeTextSelection {
    pub field_id: Option<String>,
    pub start: u32,
    pub end: u32,
    pub text: String,
}

#[derive(Debug, Clone)]
struct TimedNativeSelection {
    selection: NativeTextSelection,
    captured_at: Instant,
}

static LAST_SELECTION: OnceLock<Mutex<Option<TimedNativeSelection>>> = OnceLock::new();

fn selection_slot() -> &'static Mutex<Option<TimedNativeSelection>> {
    LAST_SELECTION.get_or_init(|| Mutex::new(None))
}

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn record_native_selection(sel: NativeTextSelection) {
    if let Ok(mut guard) = selection_slot().lock() {
        *guard = Some(TimedNativeSelection {
            selection: sel,
            captured_at: Instant::now(),
        });
    }
}

/// Returns and consumes the native selection captured right before a macOS
/// Notebook text-input right-click, if captured within the last 600ms and
/// matching `expected_field_id` when specified.
pub fn take_recent_notebook_native_selection_for(
    expected_field_id: Option<&str>,
) -> Option<NativeTextSelection> {
    let mut guard = selection_slot().lock().ok()?;
    let entry = guard.as_ref()?;
    if entry.captured_at.elapsed() > Duration::from_millis(600) {
        *guard = None;
        return None;
    }
    if let (Some(expected), Some(actual)) = (expected_field_id, entry.selection.field_id.as_deref())
        && expected != actual
    {
        return None;
    }
    guard.take().map(|e| e.selection)
}

/// Backward-compatible wrapper consuming the most recent captured selection.
pub fn take_recent_notebook_native_selection() -> Option<NativeTextSelection> {
    take_recent_notebook_native_selection_for(None)
}

/// Strictly matches ONLY Notebook inputs that bind custom
/// `.on_context_menu(...)` handlers (title, blocks, Markdown source editor,
/// tag input, channel-panel quick todo, and notebook search).
/// Modal form fields (folder rename, move search, passwords) keep macOS's
/// native Copy/Paste/Emoji context menu.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn is_notebook_editor_context_id(id: &str) -> bool {
    id == "nb-doc-title-input"
        || id == "nb-md-source-input"
        || id == "nb-tag-add-input"
        || id == "nb-rnb-quick-todo"
        || id == "notebook-search-input"
        || id.starts_with("nb-h-")
        || (id.starts_with("nb-p-") && !id.starts_with("nb-p-live-md-"))
        || id.starts_with("nb-todo-txt-")
        || id.starts_with("nb-callout-title-")
        || id.starts_with("nb-callout-txt-")
        || id.starts_with("nb-code-lang-")
        || id.starts_with("nb-code-txt-")
        || id.starts_with("nb-quote-txt-")
        || id.starts_with("nb-img-cap-")
}

/// Normalizes an AppKit accessibility identifier back to the logical key passed
/// to `editor_ops::resolve_field_selection` (`nb-doc-title-input`,
/// `nb-md-source-input`, `nb-tag-add-input`, `nb-rnb-quick-todo`,
/// `notebook-search-input`, or the bare `block_id`).
///
/// NOTE: `nb-callout-title-{bid}`, `nb-code-lang-{bid}`, and `nb-img-cap-{img}`
/// intentionally keep their full prefix so title/lang/caption selection offsets
/// are NEVER mistakenly applied to the callout/code block body.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn normalize_notebook_field_id(id: &str) -> String {
    for prefix in [
        "nb-h-",
        "nb-p-",
        "nb-todo-txt-",
        "nb-callout-txt-",
        "nb-code-txt-",
        "nb-quote-txt-",
    ] {
        if let Some(rest) = id.strip_prefix(prefix) {
            return rest.to_string();
        }
    }
    id.to_string()
}

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn is_excluded_native_input_id(id: &str) -> bool {
    id.contains("-pw")
        || id.contains("unlock")
        || id.contains("forgot")
        || id.contains("recovery")
        || id.contains("password")
        || id.starts_with("nb-sec-")
        || id.starts_with("nb-folder-")
        || id.starts_with("nb-move-")
        || id.starts_with("nb-search")
}

/// Installs the once-per-process macOS AppKit local event monitor that routes
/// right-clicks inside Notebook text inputs to NSH's `.on_context_menu(...)`
/// instead of AppKit's raw English `NSTextView` menu.
pub fn install_notebook_context_menu_bridge() {
    #[cfg(target_os = "macos")]
    {
        macos_impl::install_once();
    }
}

#[cfg(target_os = "macos")]
mod macos_impl {
    use super::{
        NativeTextSelection, is_excluded_native_input_id, is_notebook_editor_context_id,
        normalize_notebook_field_id, record_native_selection,
    };
    use block2::RcBlock;
    use objc2::{
        Encode, Encoding, msg_send,
        rc::Retained,
        runtime::{AnyClass, AnyObject, Bool},
        sel,
    };
    use objc2_core_foundation::CGPoint;
    use std::cell::RefCell;
    use std::ffi::CStr;
    use std::os::raw::c_char;
    use std::ptr::NonNull;
    use std::sync::atomic::{AtomicBool, Ordering};

    const NS_EVENT_TYPE_LEFT_MOUSE_DOWN: usize = 1;
    const NS_EVENT_TYPE_RIGHT_MOUSE_DOWN: usize = 3;
    const NS_EVENT_MASK_LEFT_MOUSE_DOWN: u64 = 1u64 << 1;
    const NS_EVENT_MASK_RIGHT_MOUSE_DOWN: u64 = 1u64 << 3;
    const NS_EVENT_MODIFIER_FLAG_CONTROL: usize = 1usize << 18;
    const MAX_SUPER_HOPS: usize = 256;

    #[repr(C)]
    #[derive(Clone, Copy, Debug)]
    struct NsRange {
        location: usize,
        length: usize,
    }

    unsafe impl Encode for NsRange {
        const ENCODING: Encoding =
            Encoding::Struct("_NSRange", &[usize::ENCODING, usize::ENCODING]);
    }

    static INSTALL_SCHEDULED: AtomicBool = AtomicBool::new(false);

    thread_local! {
        static LOCAL_MONITOR: RefCell<Option<Retained<AnyObject>>> = const { RefCell::new(None) };
    }

    pub(super) fn install_once() {
        if INSTALL_SCHEDULED.swap(true, Ordering::SeqCst) {
            return;
        }
        dispatch2::DispatchQueue::main().exec_async(|| {
            install_on_main_thread();
        });
    }

    fn install_on_main_thread() {
        LOCAL_MONITOR.with(|slot| {
            if slot.borrow().is_some() {
                return;
            }
            let Some(ns_event_cls) = AnyClass::get(c"NSEvent") else {
                return;
            };
            let mask: u64 = NS_EVENT_MASK_LEFT_MOUSE_DOWN | NS_EVENT_MASK_RIGHT_MOUSE_DOWN;
            let handler = RcBlock::new(move |event: NonNull<AnyObject>| -> *mut AnyObject {
                // SAFETY: Catch all Rust panics so nothing can ever unwind across the ObjC FFI boundary.
                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| unsafe {
                    handle_local_mouse_event(event)
                }))
                .unwrap_or(event.as_ptr())
            });
            let monitor: Option<Retained<AnyObject>> = unsafe {
                msg_send![
                    ns_event_cls,
                    addLocalMonitorForEventsMatchingMask: mask,
                    handler: &*handler
                ]
            };
            *slot.borrow_mut() = monitor;
        });
    }

    unsafe fn nsstring_to_rust(obj: &AnyObject) -> Option<String> {
        let ptr: *const c_char = unsafe { msg_send![obj, UTF8String] };
        if ptr.is_null() {
            return None;
        }
        Some(
            unsafe { CStr::from_ptr(ptr) }
                .to_string_lossy()
                .into_owned(),
        )
    }

    unsafe fn view_accessibility_id(view: &AnyObject) -> Option<String> {
        let responds: Bool =
            unsafe { msg_send![view, respondsToSelector: sel!(accessibilityIdentifier)] };
        if !responds.as_bool() {
            return None;
        }
        let ns: Option<Retained<AnyObject>> = unsafe { msg_send![view, accessibilityIdentifier] };
        ns.and_then(|s| unsafe { nsstring_to_rust(&s) })
    }

    unsafe fn is_kind_of(obj: &AnyObject, class_name: &CStr) -> bool {
        let Some(cls) = AnyClass::get(class_name) else {
            return false;
        };
        let ok: Bool = unsafe { msg_send![obj, isKindOfClass: cls] };
        ok.as_bool()
    }

    unsafe fn capture_text_view_selection(tv: &AnyObject, field_id: Option<String>) {
        let responds_range: Bool =
            unsafe { msg_send![tv, respondsToSelector: sel!(selectedRange)] };
        let responds_str: Bool = unsafe { msg_send![tv, respondsToSelector: sel!(string)] };
        if !responds_range.as_bool() || !responds_str.as_bool() {
            return;
        }
        let range: NsRange = unsafe { msg_send![tv, selectedRange] };
        if range.location == usize::MAX || range.length > 1_000_000 {
            return;
        }
        let start = range.location.min(u32::MAX as usize) as u32;
        let end = range
            .location
            .saturating_add(range.length)
            .min(u32::MAX as usize) as u32;
        let mut selected_text = String::new();
        if range.length > 0 {
            let ns_str: Option<Retained<AnyObject>> = unsafe { msg_send![tv, string] };
            if let Some(ns_str) = ns_str {
                let total_len: usize = unsafe { msg_send![&*ns_str, length] };
                if range.location.saturating_add(range.length) <= total_len {
                    let sub: Option<Retained<AnyObject>> =
                        unsafe { msg_send![&*ns_str, substringWithRange: range] };
                    if let Some(sub) = sub
                        && let Some(s) = unsafe { nsstring_to_rust(&sub) }
                    {
                        selected_text = s;
                    }
                }
            }
        }
        record_native_selection(NativeTextSelection {
            field_id,
            start,
            end,
            text: selected_text,
        });
    }

    unsafe fn is_text_view(obj: &AnyObject) -> bool {
        let cls_name = obj.class().name().to_string_lossy();
        cls_name == "NshTextView"
            || cls_name == "NshFieldEditor"
            || unsafe { is_kind_of(obj, c"NSTextView") }
    }

    unsafe fn is_secure_text_field(obj: &AnyObject) -> bool {
        let cls_name = obj.class().name().to_string_lossy();
        cls_name == "NshSecureTextField" || unsafe { is_kind_of(obj, c"NSSecureTextField") }
    }

    enum HostedEditorLookup {
        Active(Retained<AnyObject>),
        Secure,
        UnfocusedTextField,
        None,
    }

    /// Resolves the active `NSTextView` hosted by a view (`NSTextView` directly,
    /// `NSTextField.currentEditor`, `NSScrollView.documentView`, or an
    /// `NshInputPad` container's hosted editor / active `window.firstResponder`).
    unsafe fn resolve_hosted_editor(v: &AnyObject, win: &AnyObject) -> HostedEditorLookup {
        if unsafe { is_secure_text_field(v) } {
            return HostedEditorLookup::Secure;
        }
        if unsafe { is_text_view(v) } {
            return HostedEditorLookup::Active(unsafe {
                Retained::retain(v as *const AnyObject as *mut AnyObject).unwrap()
            });
        }
        let cls_name = v.class().name().to_string_lossy();
        if cls_name == "NshTextField" || unsafe { is_kind_of(v, c"NSTextField") } {
            let responds_ed: Bool =
                unsafe { msg_send![v, respondsToSelector: sel!(currentEditor)] };
            if responds_ed.as_bool() {
                let ed: Option<Retained<AnyObject>> = unsafe { msg_send![v, currentEditor] };
                if let Some(ed) = ed
                    && unsafe { is_text_view(&ed) }
                {
                    return HostedEditorLookup::Active(ed);
                }
            }
            return HostedEditorLookup::UnfocusedTextField;
        }
        if unsafe { is_kind_of(v, c"NSScrollView") } {
            let responds_doc: Bool =
                unsafe { msg_send![v, respondsToSelector: sel!(documentView)] };
            if responds_doc.as_bool() {
                let doc: Option<Retained<AnyObject>> = unsafe { msg_send![v, documentView] };
                if let Some(doc) = doc
                    && unsafe { is_text_view(&doc) }
                {
                    return HostedEditorLookup::Active(doc);
                }
            }
            return HostedEditorLookup::None;
        }
        if cls_name == "NshInputPad" {
            let subviews: Option<Retained<AnyObject>> = unsafe { msg_send![v, subviews] };
            let mut saw_unfocused_tf = false;
            if let Some(subs) = subviews {
                let count: usize = unsafe { msg_send![&*subs, count] };
                for idx in (0..count).rev() {
                    let sub: Option<Retained<AnyObject>> =
                        unsafe { msg_send![&*subs, objectAtIndex: idx] };
                    let Some(sub) = sub else { continue };
                    match unsafe { resolve_hosted_editor(&sub, win) } {
                        HostedEditorLookup::Secure => return HostedEditorLookup::Secure,
                        HostedEditorLookup::Active(tv) => return HostedEditorLookup::Active(tv),
                        HostedEditorLookup::UnfocusedTextField => saw_unfocused_tf = true,
                        HostedEditorLookup::None => {}
                    }
                }
            }
            // Fallback: check whether `window.firstResponder` is an active
            // `NSTextView` (e.g. shared field editor) descending from this pad.
            let fr: Option<Retained<AnyObject>> = unsafe { msg_send![win, firstResponder] };
            if let Some(fr) = fr
                && unsafe { is_text_view(&fr) }
            {
                let is_desc: Bool = unsafe { msg_send![&*fr, isDescendantOf: v] };
                if is_desc.as_bool() {
                    return HostedEditorLookup::Active(fr);
                }
            }
            if saw_unfocused_tf {
                return HostedEditorLookup::UnfocusedTextField;
            }
        }
        HostedEditorLookup::None
    }

    unsafe fn handle_local_mouse_event(event: NonNull<AnyObject>) -> *mut AnyObject {
        let ev = unsafe { event.as_ref() };
        let ev_type: usize = unsafe { msg_send![ev, type] };
        let is_right_down = ev_type == NS_EVENT_TYPE_RIGHT_MOUSE_DOWN;
        let is_ctrl_left_down = if ev_type == NS_EVENT_TYPE_LEFT_MOUSE_DOWN {
            let flags: usize = unsafe { msg_send![ev, modifierFlags] };
            (flags & NS_EVENT_MODIFIER_FLAG_CONTROL) != 0
        } else {
            false
        };
        if !is_right_down && !is_ctrl_left_down {
            return event.as_ptr();
        }

        let Some(win): Option<Retained<AnyObject>> = (unsafe { msg_send![ev, window] }) else {
            return event.as_ptr();
        };
        let Some(content_view): Option<Retained<AnyObject>> =
            (unsafe { msg_send![&*win, contentView] })
        else {
            return event.as_ptr();
        };

        let loc_in_win: CGPoint = unsafe { msg_send![ev, locationInWindow] };
        let nil_view: *const AnyObject = std::ptr::null();
        let sv_opt: Option<Retained<AnyObject>> = unsafe { msg_send![&*content_view, superview] };
        let hit_pt: CGPoint = if let Some(sv) = sv_opt {
            unsafe { msg_send![&*sv, convertPoint: loc_in_win, fromView: nil_view] }
        } else {
            loc_in_win
        };
        let Some(hit): Option<Retained<AnyObject>> =
            (unsafe { msg_send![&*content_view, hitTest: hit_pt] })
        else {
            return event.as_ptr();
        };

        let mut is_hosted_text = false;
        let mut matched_field_id: Option<String> = None;
        let mut text_view: Option<Retained<AnyObject>> = None;
        let mut confirmed_unfocused_tf = false;
        let mut root_nsh_view: Option<Retained<AnyObject>> = None;

        let mut cur: Option<Retained<AnyObject>> = Some(hit);
        let mut hops = 0usize;
        while let Some(v) = cur {
            if hops >= MAX_SUPER_HOPS {
                break;
            }
            hops += 1;

            let cls_name = v.class().name().to_string_lossy();
            if unsafe { is_secure_text_field(&v) } {
                return event.as_ptr();
            }

            if cls_name == "NshTextView"
                || cls_name == "NshFieldEditor"
                || cls_name == "NshTextField"
                || cls_name == "NshInputPad"
                || cls_name == "NshInputPointer"
                || unsafe { is_kind_of(&v, c"NSTextView") }
                || unsafe { is_kind_of(&v, c"NSTextField") }
            {
                is_hosted_text = true;
            }

            if text_view.is_none() {
                match unsafe { resolve_hosted_editor(&v, &win) } {
                    HostedEditorLookup::Secure => return event.as_ptr(),
                    HostedEditorLookup::Active(tv) => {
                        text_view = Some(tv);
                        confirmed_unfocused_tf = false;
                    }
                    HostedEditorLookup::UnfocusedTextField => {
                        confirmed_unfocused_tf = true;
                    }
                    HostedEditorLookup::None => {}
                }
            }

            if cls_name == "NshView" {
                root_nsh_view = Some(v.clone());
            }

            if let Some(aid) = unsafe { view_accessibility_id(&v) } {
                if is_excluded_native_input_id(&aid) {
                    return event.as_ptr();
                }
                if matched_field_id.is_none() && is_notebook_editor_context_id(&aid) {
                    matched_field_id = Some(normalize_notebook_field_id(&aid));
                }
            }

            cur = unsafe { msg_send![&*v, superview] };
        }

        if !is_hosted_text || matched_field_id.is_none() {
            return event.as_ptr();
        }
        let Some(root_view) = root_nsh_view else {
            return event.as_ptr();
        };

        if let Some(tv) = text_view {
            unsafe { capture_text_view_selection(&tv, matched_field_id) };
        } else if confirmed_unfocused_tf {
            // Confirmed unfocused single-line NSTextField with no active field
            // editor: clear any stale selection rather than clobbering an active
            // editor's `.on_selection_change` state.
            record_native_selection(NativeTextSelection {
                field_id: matched_field_id,
                start: 0,
                end: 0,
                text: String::new(),
            });
        }

        // Forward BOTH RightMouseDown and Control+LeftMouseDown to NshView's
        // `rightMouseDown:` so NSH triggers our `.on_context_menu(...)` handler.
        let _: () = unsafe { msg_send![&*root_view, rightMouseDown: event.as_ptr()] };
        // Swallow the event so AppKit never pops up NSTextView's default English NSMenu.
        std::ptr::null_mut()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_and_normalizes_actual_notebook_input_test_ids() {
        assert!(is_notebook_editor_context_id("nb-doc-title-input"));
        assert_eq!(
            normalize_notebook_field_id("nb-doc-title-input"),
            "nb-doc-title-input"
        );
        assert!(is_notebook_editor_context_id("nb-md-source-input"));
        assert!(is_notebook_editor_context_id("nb-tag-add-input"));
        assert!(is_notebook_editor_context_id("nb-rnb-quick-todo"));
        assert!(is_notebook_editor_context_id("notebook-search-input"));

        for (raw, expected_bid) in [
            ("nb-h-blk_1", "blk_1"),
            ("nb-p-p_42", "p_42"),
            ("nb-todo-txt-t_7", "t_7"),
            ("nb-callout-txt-c_1", "c_1"),
            ("nb-code-txt-k_2", "k_2"),
            ("nb-quote-txt-q_3", "q_3"),
            ("nb-callout-title-c_1", "nb-callout-title-c_1"),
            ("nb-code-lang-k_2", "nb-code-lang-k_2"),
            ("nb-img-cap-im_9", "nb-img-cap-im_9"),
        ] {
            assert!(
                is_notebook_editor_context_id(raw),
                "expected match for {raw}"
            );
            assert_eq!(normalize_notebook_field_id(raw), expected_bid);
        }
        assert!(!is_notebook_editor_context_id("nb-p-live-md-p_42"));
        assert!(!is_excluded_native_input_id("nb-rnb-note-preview"));
        assert!(!is_excluded_native_input_id("nb-rnb-quick-todo"));
        assert!(!is_excluded_native_input_id("nb-tag-add-input"));
        assert!(is_excluded_native_input_id("nb-rnb-unlock-pw"));
        assert!(is_excluded_native_input_id("nb-sec-old-pw"));
        assert!(is_excluded_native_input_id("nb-folder-name-input"));
    }
}
