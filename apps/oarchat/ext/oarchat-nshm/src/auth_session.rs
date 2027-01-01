//! Pure Rust in-app OAuth / Enterprise SSO authentication session bridge (RFC 8252).
//!
//! Matches Slack / Linear / Notion / Discord and Google OAuth security policies
//! (never embedded `WKWebView` / `WebView`, which Google blocks with `403 disallowed_useragent`):
//! - **iOS**: `ASWebAuthenticationSession` (`AuthenticationServices.framework`) anchored to
//!   the active `UIWindow`, sharing Safari's existing Google session & Passkeys
//!   (`prefersEphemeralWebBrowserSession = NO`), auto-intercepting `oarchat://` redirects
//!   and delivering the callback URL or user cancellation directly to Rust.
//! - **Android**: Chrome Custom Tabs (`Intent.ACTION_VIEW` with documented
//!   `android.support.customtabs.extra.SESSION` Binder extra and theme-matched toolbar)
//!   launched inside the active OarChat `Activity` task (without `FLAG_ACTIVITY_NEW_TASK`)
//!   so Google auth opens as an in-app browser sheet and auto-dismisses on `oarchat://`.
//! - **Desktop / Web**: returns [`NativeAuthSessionResult::Unavailable`] so callers use
//!   the system browser (desktop) or same-tab navigation (web).

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NativeAuthSessionResult {
    /// iOS `ASWebAuthenticationSession` intercepted the callback URL directly (e.g. `oarchat://oauth#...`).
    CallbackUrl(String),
    /// User explicitly dismissed or cancelled the in-app authentication sheet.
    Cancelled,
    /// Android Chrome Custom Tabs opened in-app; callback will arrive via `oarchat://` scheme open.
    LaunchedInApp,
    /// Platform has no mobile in-app auth session (or host window is unavailable); caller should fall back.
    Unavailable,
    /// Native auth session attempted to launch or complete but failed.
    Failed(String),
}

pub fn is_valid_auth_session_inputs(url: &str, callback_scheme: &str) -> bool {
    let u = url.trim();
    let s = callback_scheme.trim();
    let scheme_ok = !s.is_empty()
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'-' | b'.'));
    let url_ok = (u.starts_with("https://") || u.starts_with("http://"))
        && !u.chars().any(|c| c.is_whitespace() || c.is_control());
    scheme_ok && url_ok
}

/// Starts a platform-native mobile in-app authentication session.
///
/// `toolbar_argb` is a theme token ARGB color (e.g. from `oarchat_theme::TidePalette`)
/// used to tint the Android Chrome Custom Tabs toolbar.
pub fn start_in_app_auth_session<F>(
    url: String,
    callback_scheme: String,
    dark_mode: bool,
    toolbar_argb: u32,
    on_done: F,
) where
    F: FnOnce(NativeAuthSessionResult) + Send + 'static,
{
    if !is_valid_auth_session_inputs(&url, &callback_scheme) {
        on_done(NativeAuthSessionResult::Failed(
            "invalid auth session url or callback scheme".into(),
        ));
        return;
    }

    #[cfg(target_os = "ios")]
    {
        let _ = (dark_mode, toolbar_argb);
        let cb = std::sync::Arc::new(std::sync::Mutex::new(Some(
            Box::new(on_done) as Box<dyn FnOnce(NativeAuthSessionResult) + Send + 'static>
        )));
        dispatch2::DispatchQueue::main().exec_async(move || {
            ios_auth::present_web_auth_session(&url, &callback_scheme, cb);
        });
    }

    #[cfg(target_os = "android")]
    {
        let _ = callback_scheme;
        nsh_core::prelude::spawn(async move {
            let res = nsh_core::prelude::run_on_main_thread(move || {
                android_auth::launch_custom_tab(&url, dark_mode, toolbar_argb)
            })
            .await
            .unwrap_or(NativeAuthSessionResult::Unavailable);
            on_done(res);
        });
    }

    #[cfg(not(any(target_os = "ios", target_os = "android")))]
    {
        let _ = (url, callback_scheme, dark_mode, toolbar_argb);
        on_done(NativeAuthSessionResult::Unavailable);
    }
}

#[cfg(any(target_os = "ios", test))]
const AS_WEB_AUTH_ERROR_DOMAIN: &str = "com.apple.AuthenticationServices.WebAuthenticationSession";
#[cfg(any(target_os = "ios", test))]
const AS_WEB_AUTH_ERROR_CANCELED_LOGIN: isize = 1;

#[cfg(any(target_os = "ios", test))]
fn is_as_web_auth_cancelled(domain: Option<&str>, code: isize) -> bool {
    code == AS_WEB_AUTH_ERROR_CANCELED_LOGIN && domain == Some(AS_WEB_AUTH_ERROR_DOMAIN)
}

#[cfg(target_os = "ios")]
pub(crate) fn is_ios_auth_session_active() -> bool {
    ios_auth::is_auth_session_active()
}

#[cfg(target_os = "ios")]
mod ios_auth {
    use super::{NativeAuthSessionResult, is_as_web_auth_cancelled};
    use crate::share::{apple_helpers, ios_impl};
    use block2::RcBlock;
    use objc2::{
        DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send,
        rc::{Allocated, Retained},
        runtime::{AnyClass, AnyObject, Bool, NSObject, NSObjectProtocol},
    };
    use std::cell::RefCell;
    use std::ffi::CStr;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::{Arc, Mutex};

    #[link(name = "AuthenticationServices", kind = "framework")]
    unsafe extern "C" {}

    type DoneCallback =
        Arc<Mutex<Option<Box<dyn FnOnce(NativeAuthSessionResult) + Send + 'static>>>>;

    static NEXT_SESSION_ID: AtomicU64 = AtomicU64::new(1);

    struct ActiveAuthSession {
        id: u64,
        session: Retained<AnyObject>,
        _provider: Retained<AuthPresentationContextProvider>,
    }

    struct ProviderIvars {
        window: Retained<AnyObject>,
    }

    define_class!(
        #[unsafe(super(NSObject))]
        #[thread_kind = MainThreadOnly]
        #[ivars = ProviderIvars]
        struct AuthPresentationContextProvider;

        unsafe impl NSObjectProtocol for AuthPresentationContextProvider {}

        impl AuthPresentationContextProvider {
            #[unsafe(method(presentationAnchorForWebAuthenticationSession:))]
            fn presentation_anchor(&self, _session: &AnyObject) -> *mut AnyObject {
                Retained::as_ptr(&self.ivars().window) as *mut AnyObject
            }
        }
    );

    thread_local! {
        static ACTIVE_SESSION: RefCell<Option<ActiveAuthSession>> = const { RefCell::new(None) };
    }

    pub(crate) fn is_auth_session_active() -> bool {
        ACTIVE_SESSION.with_borrow(Option::is_some)
    }

    fn finish_once(cb: &DoneCallback, result: NativeAuthSessionResult) {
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

    fn clear_active_session_on_main(expected_id: u64) {
        dispatch2::DispatchQueue::main().exec_async(move || {
            ACTIVE_SESSION.with_borrow_mut(|slot| {
                if slot.as_ref().is_some_and(|active| active.id == expected_id) {
                    let _ = slot.take();
                }
            });
        });
    }

    pub(super) fn present_web_auth_session(
        url: &str,
        callback_scheme: &str,
        on_done: DoneCallback,
    ) {
        present_web_auth_session_with_retries(
            url.to_string(),
            callback_scheme.to_string(),
            3,
            on_done,
        );
    }

    fn present_web_auth_session_with_retries(
        url: String,
        callback_scheme: String,
        retries_left: u8,
        on_done: DoneCallback,
    ) {
        let Some(mtm) = MainThreadMarker::new() else {
            finish_once(&on_done, NativeAuthSessionResult::Unavailable);
            return;
        };
        // Never cancel and immediately re-start an active `ASWebAuthenticationSession` on the
        // same main-queue turn while its `SFAuthenticationViewController` sheet is presenting
        // or dismissing — reject duplicate double-taps cleanly.
        if ACTIVE_SESSION.with_borrow(Option::is_some) {
            finish_once(&on_done, NativeAuthSessionResult::Cancelled);
            return;
        }
        match unsafe { ios_impl::root_vc_for_presentation() } {
            ios_impl::RootPresentationTarget::Ready(_) => {}
            ios_impl::RootPresentationTarget::Busy if retries_left > 0 => {
                let when = dispatch2::DispatchTime::NOW.time(220_000_000);
                let _ = dispatch2::DispatchQueue::main().after(when, move || {
                    present_web_auth_session_with_retries(
                        url,
                        callback_scheme,
                        retries_left - 1,
                        on_done,
                    );
                });
                return;
            }
            ios_impl::RootPresentationTarget::Busy => {
                finish_once(&on_done, NativeAuthSessionResult::Cancelled);
                return;
            }
            ios_impl::RootPresentationTarget::Unavailable => {
                finish_once(&on_done, NativeAuthSessionResult::Unavailable);
                return;
            }
        }
        let (Some(session_cls), Some(url_cls), Some(window)) = (
            AnyClass::get(c"ASWebAuthenticationSession"),
            AnyClass::get(c"NSURL"),
            unsafe { ios_impl::active_window() },
        ) else {
            finish_once(&on_done, NativeAuthSessionResult::Unavailable);
            return;
        };

        unsafe {
            let Some(ns_url_str) = apple_helpers::nsstring_from_str(&url) else {
                finish_once(
                    &on_done,
                    NativeAuthSessionResult::Failed("invalid NSString for auth url".into()),
                );
                return;
            };
            let ns_url: Option<Retained<AnyObject>> =
                msg_send![url_cls, URLWithString: &*ns_url_str];
            let Some(ns_url) = ns_url else {
                finish_once(
                    &on_done,
                    NativeAuthSessionResult::Failed("invalid NSURL for auth url".into()),
                );
                return;
            };
            let Some(ns_scheme) = apple_helpers::nsstring_from_str(&callback_scheme) else {
                finish_once(
                    &on_done,
                    NativeAuthSessionResult::Failed("invalid callback scheme".into()),
                );
                return;
            };

            let session_id = NEXT_SESSION_ID.fetch_add(1, Ordering::Relaxed);
            let cb_for_block = on_done.clone();
            let completion =
                RcBlock::new(move |callback_url: *mut AnyObject, error: *mut AnyObject| {
                    let result = if !callback_url.is_null() {
                        let abs: Option<Retained<AnyObject>> =
                            msg_send![&*callback_url, absoluteString];
                        match abs.as_deref().and_then(|s| nsstring_to_rust(s)) {
                            Some(s) if !s.is_empty() => NativeAuthSessionResult::CallbackUrl(s),
                            _ => NativeAuthSessionResult::Failed(
                                "ASWebAuthenticationSession returned empty callback URL".into(),
                            ),
                        }
                    } else if !error.is_null() {
                        let code: isize = msg_send![&*error, code];
                        let domain_obj: Option<Retained<AnyObject>> = msg_send![&*error, domain];
                        let domain = domain_obj.as_deref().and_then(|s| nsstring_to_rust(s));
                        if is_as_web_auth_cancelled(domain.as_deref(), code) {
                            NativeAuthSessionResult::Cancelled
                        } else {
                            let desc: Option<Retained<AnyObject>> =
                                msg_send![&*error, localizedDescription];
                            let msg = desc
                                .as_deref()
                                .and_then(|s| nsstring_to_rust(s))
                                .unwrap_or_else(|| format!("auth session error {code}"));
                            NativeAuthSessionResult::Failed(msg)
                        }
                    } else {
                        NativeAuthSessionResult::Cancelled
                    };
                    clear_active_session_on_main(session_id);
                    finish_once(&cb_for_block, result);
                });

            let alloc: Allocated<AnyObject> = msg_send![session_cls, alloc];
            let session: Option<Retained<AnyObject>> = msg_send![
                alloc,
                initWithURL: &*ns_url,
                callbackURLScheme: &*ns_scheme,
                completionHandler: &*completion
            ];
            let Some(session) = session else {
                finish_once(&on_done, NativeAuthSessionResult::Unavailable);
                return;
            };

            let provider =
                AuthPresentationContextProvider::alloc(mtm).set_ivars(ProviderIvars { window });
            let provider: Retained<AuthPresentationContextProvider> =
                msg_send![super(provider), init];
            let _: () = msg_send![&*session, setPresentationContextProvider: &*provider];
            // Share Safari's Google session & Passkeys (same as Slack / Linear / Notion).
            let _: () = msg_send![&*session, setPrefersEphemeralWebBrowserSession: Bool::NO];

            ACTIVE_SESSION.with_borrow_mut(|slot| {
                if let Some(prev) = slot.take() {
                    let _: () = msg_send![&*prev.session, cancel];
                }
                *slot = Some(ActiveAuthSession {
                    id: session_id,
                    session: session.clone(),
                    _provider: provider,
                });
            });

            let started: Bool = msg_send![&*session, start];
            if !started.as_bool() {
                ACTIVE_SESSION.with_borrow_mut(|slot| {
                    if slot.as_ref().is_some_and(|active| active.id == session_id) {
                        let _ = slot.take();
                    }
                });
                finish_once(
                    &on_done,
                    NativeAuthSessionResult::Failed(
                        "ASWebAuthenticationSession failed to start".into(),
                    ),
                );
            }
        }
    }
}

#[cfg(target_os = "android")]
mod android_auth {
    use super::NativeAuthSessionResult;
    use jni::JNIEnv;
    use jni::objects::{JObject, JValue};

    // Public documented AndroidX Custom Tabs Intent extra keys (stable since Chrome 45).
    const EXTRA_SESSION: &str = "android.support.customtabs.extra.SESSION";
    const EXTRA_TOOLBAR_COLOR: &str = "android.support.customtabs.extra.TOOLBAR_COLOR";
    const EXTRA_TITLE_VISIBILITY: &str = "android.support.customtabs.extra.TITLE_VISIBILITY";
    const EXTRA_ENABLE_URLBAR_HIDING: &str =
        "android.support.customtabs.extra.ENABLE_URLBAR_HIDING";
    const EXTRA_SHARE_MENU_ITEM: &str = "android.support.customtabs.extra.SHARE_MENU_ITEM";
    const EXTRA_SHARE_STATE: &str = "androidx.browser.customtabs.extra.SHARE_STATE";
    const EXTRA_COLOR_SCHEME: &str = "androidx.browser.customtabs.extra.COLOR_SCHEME";
    const SHOW_PAGE_TITLE: i32 = 1;
    const SHARE_STATE_OFF: i32 = 2;
    const COLOR_SCHEME_LIGHT: i32 = 1;
    const COLOR_SCHEME_DARK: i32 = 2;

    pub(super) fn launch_custom_tab(
        url: &str,
        dark_mode: bool,
        toolbar_argb: u32,
    ) -> NativeAuthSessionResult {
        let ctx = ndk_context::android_context();
        if ctx.vm().is_null() {
            return NativeAuthSessionResult::Unavailable;
        }
        // SAFETY: `nsh-platform-android` initializes `ndk_context` with a valid JavaVM.
        let Ok(vm) = (unsafe { jni::JavaVM::from_raw(ctx.vm().cast()) }) else {
            return NativeAuthSessionResult::Unavailable;
        };
        let Ok(mut env) = vm.attach_current_thread() else {
            return NativeAuthSessionResult::Unavailable;
        };
        let res = env.with_local_frame(64, |env| {
            launch_on_activity(env, url, dark_mode, toolbar_argb)
        });
        if env.exception_check().unwrap_or(false) {
            let _ = env.exception_clear();
            return NativeAuthSessionResult::Unavailable;
        }
        match res {
            Ok(outcome) => outcome,
            Err(_) => NativeAuthSessionResult::Unavailable,
        }
    }

    fn launch_on_activity(
        env: &mut JNIEnv<'_>,
        url: &str,
        dark_mode: bool,
        toolbar_argb: u32,
    ) -> jni::errors::Result<NativeAuthSessionResult> {
        let Some(activity_ref) = nsh::presenting_activity(env)? else {
            return Ok(NativeAuthSessionResult::Unavailable);
        };
        let activity = activity_ref.as_obj();

        let action_view = env.new_string("android.intent.action.VIEW")?;
        let url_jstr = env.new_string(url)?;
        let uri = env
            .call_static_method(
                "android/net/Uri",
                "parse",
                "(Ljava/lang/String;)Landroid/net/Uri;",
                &[JValue::Object(&url_jstr)],
            )?
            .l()?;
        if uri.is_null() {
            return Ok(NativeAuthSessionResult::Failed(
                "Uri.parse returned null".into(),
            ));
        }

        let intent = env.new_object(
            "android/content/Intent",
            "(Ljava/lang/String;Landroid/net/Uri;)V",
            &[JValue::Object(&action_view), JValue::Object(&uri)],
        )?;

        // Attaching EXTRA_SESSION with a null IBinder activates in-app Custom Tabs mode
        // in Chrome / Edge / Firefox / Brave / Samsung Internet without requiring extra AARs.
        let bundle = env.new_object("android/os/Bundle", "()V", &[])?;
        let k_session = env.new_string(EXTRA_SESSION)?;
        let null_binder = JObject::null();
        env.call_method(
            &bundle,
            "putBinder",
            "(Ljava/lang/String;Landroid/os/IBinder;)V",
            &[JValue::Object(&k_session), JValue::Object(&null_binder)],
        )?;
        let _ = env.call_method(
            &intent,
            "putExtras",
            "(Landroid/os/Bundle;)Landroid/content/Intent;",
            &[JValue::Object(&bundle)],
        )?;

        let k_toolbar = env.new_string(EXTRA_TOOLBAR_COLOR)?;
        let _ = env.call_method(
            &intent,
            "putExtra",
            "(Ljava/lang/String;I)Landroid/content/Intent;",
            &[JValue::Object(&k_toolbar), JValue::Int(toolbar_argb as i32)],
        )?;

        let k_scheme = env.new_string(EXTRA_COLOR_SCHEME)?;
        let scheme_val = if dark_mode {
            COLOR_SCHEME_DARK
        } else {
            COLOR_SCHEME_LIGHT
        };
        let _ = env.call_method(
            &intent,
            "putExtra",
            "(Ljava/lang/String;I)Landroid/content/Intent;",
            &[JValue::Object(&k_scheme), JValue::Int(scheme_val)],
        )?;

        let k_title = env.new_string(EXTRA_TITLE_VISIBILITY)?;
        let _ = env.call_method(
            &intent,
            "putExtra",
            "(Ljava/lang/String;I)Landroid/content/Intent;",
            &[JValue::Object(&k_title), JValue::Int(SHOW_PAGE_TITLE)],
        )?;

        let k_hide = env.new_string(EXTRA_ENABLE_URLBAR_HIDING)?;
        let _ = env.call_method(
            &intent,
            "putExtra",
            "(Ljava/lang/String;Z)Landroid/content/Intent;",
            &[JValue::Object(&k_hide), JValue::Bool(1)],
        )?;

        let k_share = env.new_string(EXTRA_SHARE_MENU_ITEM)?;
        let _ = env.call_method(
            &intent,
            "putExtra",
            "(Ljava/lang/String;Z)Landroid/content/Intent;",
            &[JValue::Object(&k_share), JValue::Bool(0)],
        )?;

        let k_share_state = env.new_string(EXTRA_SHARE_STATE)?;
        let _ = env.call_method(
            &intent,
            "putExtra",
            "(Ljava/lang/String;I)Landroid/content/Intent;",
            &[JValue::Object(&k_share_state), JValue::Int(SHARE_STATE_OFF)],
        )?;

        // Launch inside the active Activity task (NO FLAG_ACTIVITY_NEW_TASK) so the
        // Custom Tab renders in-app and auto-dismisses when `oarchat://` returns.
        env.call_method(
            activity,
            "startActivity",
            "(Landroid/content/Intent;)V",
            &[JValue::Object(&intent)],
        )?;
        Ok(NativeAuthSessionResult::LaunchedInApp)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_auth_session_inputs() {
        assert!(is_valid_auth_session_inputs(
            "https://accounts.google.com/o/oauth2/v2/auth?client_id=abc",
            "oarchat"
        ));
        assert!(is_valid_auth_session_inputs(
            "http://127.0.0.1:8091/v1/auth/sso/acme/oidc/authorize",
            "oarchat"
        ));
        assert!(!is_valid_auth_session_inputs(
            "javascript:alert(1)",
            "oarchat"
        ));
        assert!(!is_valid_auth_session_inputs(
            "https://accounts.google.com/a b",
            "oarchat"
        ));
        assert!(!is_valid_auth_session_inputs(
            "https://accounts.google.com",
            ""
        ));
        assert!(!is_valid_auth_session_inputs(
            "https://accounts.google.com",
            "oarchat://bad"
        ));
    }

    #[test]
    fn as_web_auth_cancellation_requires_matching_error_domain_and_code() {
        assert!(is_as_web_auth_cancelled(
            Some(AS_WEB_AUTH_ERROR_DOMAIN),
            AS_WEB_AUTH_ERROR_CANCELED_LOGIN
        ));
        assert!(!is_as_web_auth_cancelled(
            Some("NSURLErrorDomain"),
            AS_WEB_AUTH_ERROR_CANCELED_LOGIN
        ));
        assert!(!is_as_web_auth_cancelled(
            None,
            AS_WEB_AUTH_ERROR_CANCELED_LOGIN
        ));
        assert!(!is_as_web_auth_cancelled(Some(AS_WEB_AUTH_ERROR_DOMAIN), 2));
    }

    #[test]
    fn desktop_host_returns_unavailable_for_graceful_fallback() {
        let seen = std::sync::Arc::new(std::sync::Mutex::new(None));
        let slot = seen.clone();
        start_in_app_auth_session(
            "https://accounts.google.com/o/oauth2/v2/auth".into(),
            "oarchat".into(),
            false,
            0,
            move |res| {
                *slot.lock().unwrap() = Some(res);
            },
        );
        #[cfg(not(any(target_os = "ios", target_os = "android")))]
        assert_eq!(
            *seen.lock().unwrap(),
            Some(NativeAuthSessionResult::Unavailable)
        );
    }
}
