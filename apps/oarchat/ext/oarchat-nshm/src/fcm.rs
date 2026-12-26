//! Android Firebase Cloud Messaging (FCM) JNI bridge and foreign notification
//! deep-link router for OarChat (`oarchat-nshm`).
//!
//! - Calls into `com.oarchat.fcm.OarChatFcmBridge` when the app is packaged with
//!   Firebase libraries (`scripts/android/prepare_fcm_libraries.py`).
//! - Gracefully degrades to a silent no-op when packaged without Google Play
//!   Services / `google-services.json` (FOSS / sideload / non-Android builds).
//! - Receives background & cold-start notification tap extras (`workspace_id`,
//!   `channel_id`, `message_id`) through `nsh-platform-android`'s
//!   `ForeignNotificationHandler`.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::VecDeque;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Mutex, OnceLock};
use std::task::{Context, Poll, Waker};
use uuid::Uuid;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FcmDeviceRegistration {
    pub platform: &'static str,
    pub provider: &'static str,
    pub token: String,
    pub bundle_id: String,
    pub device_name: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct PushDeepLinkTarget {
    pub workspace_id: Uuid,
    pub channel_id: Uuid,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub support_session_id: Option<Uuid>,
    pub message_id: Option<Uuid>,
}

pub(crate) struct AsyncEventQueue<T> {
    items: VecDeque<T>,
    wakers: Vec<Waker>,
}

impl<T> Default for AsyncEventQueue<T> {
    fn default() -> Self {
        Self {
            items: VecDeque::new(),
            wakers: Vec::new(),
        }
    }
}

impl<T> AsyncEventQueue<T> {
    pub(crate) fn push_take_wakers(&mut self, item: T) -> Vec<Waker> {
        if self.items.len() >= 32 {
            self.items.pop_front();
        }
        self.items.push_back(item);
        std::mem::take(&mut self.wakers)
    }

    pub(crate) fn clear_items(&mut self) {
        self.items.clear();
    }

    pub(crate) fn poll_next(&mut self, cx: &mut Context<'_>) -> Poll<T> {
        if let Some(item) = self.items.pop_front() {
            return Poll::Ready(item);
        }
        if !self.wakers.iter().any(|w| w.will_wake(cx.waker())) {
            self.wakers.push(cx.waker().clone());
        }
        Poll::Pending
    }
}

pub(crate) struct QueueNextFuture<T: 'static>(pub(crate) &'static Mutex<AsyncEventQueue<T>>);

impl<T: 'static> Future for QueueNextFuture<T> {
    type Output = T;

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let mut q = self.0.lock().unwrap_or_else(|e| e.into_inner());
        q.poll_next(cx)
    }
}

fn fcm_token_queue() -> &'static Mutex<AsyncEventQueue<FcmDeviceRegistration>> {
    static Q: OnceLock<Mutex<AsyncEventQueue<FcmDeviceRegistration>>> = OnceLock::new();
    Q.get_or_init(|| Mutex::new(AsyncEventQueue::default()))
}

fn latest_fcm_registration_slot() -> &'static Mutex<Option<FcmDeviceRegistration>> {
    static SLOT: OnceLock<Mutex<Option<FcmDeviceRegistration>>> = OnceLock::new();
    SLOT.get_or_init(|| Mutex::new(None))
}

fn push_deep_link_queue() -> &'static Mutex<AsyncEventQueue<PushDeepLinkTarget>> {
    static Q: OnceLock<Mutex<AsyncEventQueue<PushDeepLinkTarget>>> = OnceLock::new();
    Q.get_or_init(|| Mutex::new(AsyncEventQueue::default()))
}

fn parse_uuid_field(obj: &serde_json::Map<String, Value>, key: &str) -> Option<Uuid> {
    obj.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .and_then(|s| Uuid::parse_str(s).ok())
        .filter(|id| !id.is_nil())
}

/// Extracts OarChat push notification deep-link coordinates (`workspace_id`,
/// `channel_id` or `support_session_id`, optional `message_id`) from Android `Intent`
/// extras or iOS APNs `userInfo` JSON.
pub fn parse_push_deep_link_extras(extras: &Value) -> Option<PushDeepLinkTarget> {
    let obj = extras.as_object()?;
    let workspace_id = parse_uuid_field(obj, "workspace_id")?;
    let message_id = parse_uuid_field(obj, "message_id");
    let is_support = obj
        .get("target_kind")
        .and_then(Value::as_str)
        .is_some_and(|k| k.eq_ignore_ascii_case("support"));
    if let Some(sid) = parse_uuid_field(obj, "support_session_id").or_else(|| {
        is_support
            .then(|| parse_uuid_field(obj, "channel_id"))
            .flatten()
    }) {
        return Some(PushDeepLinkTarget {
            workspace_id,
            channel_id: Uuid::nil(),
            support_session_id: Some(sid),
            message_id,
        });
    }
    let channel_id = parse_uuid_field(obj, "channel_id")?;
    Some(PushDeepLinkTarget {
        workspace_id,
        channel_id,
        support_session_id: None,
        message_id,
    })
}

/// Records an incoming FCM registration token (invoked from JNI `nativeOnFcmToken`
/// or cached startup lookup) and wakes any async listener in `next_fcm_registration`.
pub fn record_fcm_registration(
    token: String,
    device_name: String,
) -> Option<FcmDeviceRegistration> {
    let clean_token = token.trim().to_string();
    if clean_token.len() < 16 || clean_token.chars().any(char::is_whitespace) {
        return None;
    }
    let clean_name = device_name
        .trim()
        .chars()
        .filter(|c| !c.is_control())
        .take(128)
        .collect::<String>();
    let reg = FcmDeviceRegistration {
        platform: "android",
        provider: "fcm",
        token: clean_token,
        bundle_id: crate::LegacyUpgradeIdentifiers::ANDROID_APPLICATION_ID.to_string(),
        device_name: if clean_name.is_empty() {
            "Android".to_string()
        } else {
            clean_name
        },
    };
    *latest_fcm_registration_slot()
        .lock()
        .unwrap_or_else(|e| e.into_inner()) = Some(reg.clone());
    let wakers = {
        let mut q = fcm_token_queue().lock().unwrap_or_else(|e| e.into_inner());
        q.push_take_wakers(reg.clone())
    };
    for w in wakers {
        w.wake();
    }
    Some(reg)
}

/// Clears cached in-memory FCM registration & queued token/deep-link events (used for clean test isolation).
pub fn clear_cached_fcm_registration() {
    *latest_fcm_registration_slot()
        .lock()
        .unwrap_or_else(|e| e.into_inner()) = None;
    fcm_token_queue()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clear_items();
    push_deep_link_queue()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clear_items();
}

/// Queues a parsed push notification deep-link target for the main client store.
pub fn enqueue_push_deep_link(target: PushDeepLinkTarget) {
    let wakers = {
        let mut q = push_deep_link_queue()
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        q.push_take_wakers(target)
    };
    for w in wakers {
        w.wake();
    }
}

/// Returns the most recently acquired Android FCM registration, if any.
pub fn current_android_fcm_registration() -> Option<FcmDeviceRegistration> {
    let cached = latest_fcm_registration_slot()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    if cached.is_some() {
        return cached;
    }
    #[cfg(target_os = "android")]
    {
        if let Some((token, device_name)) = android_fcm::read_cached_token_and_device_name() {
            return record_fcm_registration(token, device_name);
        }
    }
    None
}

/// Awaits the next Android FCM token registration or refresh event.
pub fn next_fcm_registration() -> impl Future<Output = FcmDeviceRegistration> + 'static {
    QueueNextFuture(fcm_token_queue())
}

/// Awaits the next OS push notification tap carrying OarChat deep-link coordinates.
pub fn next_push_deep_link() -> impl Future<Output = PushDeepLinkTarget> + 'static {
    QueueNextFuture(push_deep_link_queue())
}

/// Installs Android's `ForeignNotificationHandler` on the UI thread so cold-start
/// and background FCM notification taps route into [`next_push_deep_link`].
///
/// Must be called on the Android main/UI thread (`nsh_core::prelude::run_on_main_thread`).
/// No-op on non-Android platforms.
pub fn install_android_push_handlers() {
    #[cfg(target_os = "android")]
    {
        android_fcm::install_foreign_notification_handler();
    }
}

/// Initializes Firebase Messaging on Android and triggers an asynchronous FCM token
/// fetch (`OarChatFcmBridge.initAndFetchToken`).
///
/// Returns `true` when Firebase Messaging is bundled and initialized; returns `false`
/// silently on non-Android platforms or FOSS builds packaged without `google-services.json`.
pub fn start_android_fcm_registration() -> bool {
    #[cfg(target_os = "android")]
    {
        android_fcm::init_and_fetch_token()
    }
    #[cfg(not(target_os = "android"))]
    {
        false
    }
}

/// Returns `true` when Android Firebase Messaging classes are confirmed absent
/// (FOSS build packaged without Firebase AARs), suppressing fruitless registration retries.
pub fn is_android_fcm_unavailable() -> bool {
    #[cfg(target_os = "android")]
    {
        android_fcm::is_bridge_class_missing()
    }
    #[cfg(not(target_os = "android"))]
    {
        false
    }
}

#[cfg(target_os = "android")]
mod android_fcm {
    use super::{enqueue_push_deep_link, parse_push_deep_link_extras, record_fcm_registration};
    use jni::JNIEnv;
    use jni::objects::{GlobalRef, JClass, JObject, JString, JValue};
    use nsh::notifications::{
        ForeignNotification, ForeignNotificationHandler, set_foreign_handler,
    };
    use std::mem::ManuallyDrop;
    use std::sync::OnceLock;
    use std::sync::atomic::{AtomicBool, Ordering};

    const BRIDGE_CLASS_DOT: &str = "com.oarchat.fcm.OarChatFcmBridge";

    static BRIDGE_CLASS_REF: OnceLock<GlobalRef> = OnceLock::new();
    static BRIDGE_CLASS_MISSING: AtomicBool = AtomicBool::new(false);

    pub(super) fn is_bridge_class_missing() -> bool {
        BRIDGE_CLASS_MISSING.load(Ordering::Acquire)
    }

    struct OarChatForeignNotificationHandler;

    impl ForeignNotificationHandler for OarChatForeignNotificationHandler {
        fn pressed(&self, notification: &ForeignNotification) {
            if let Some(target) = parse_push_deep_link_extras(&notification.extras) {
                enqueue_push_deep_link(target);
            }
        }
    }

    pub(super) fn install_foreign_notification_handler() {
        static INSTALLED: AtomicBool = AtomicBool::new(false);
        if !INSTALLED.swap(true, Ordering::SeqCst) {
            set_foreign_handler(OarChatForeignNotificationHandler);
        }
    }

    fn with_android_ctx<T>(
        f: impl for<'local> FnOnce(&mut JNIEnv<'local>, &JObject<'local>) -> jni::errors::Result<T>,
    ) -> Option<T> {
        let ctx = ndk_context::android_context();
        if ctx.vm().is_null() || ctx.context().is_null() {
            return None;
        }
        // SAFETY: `nsh-platform-android` initializes `ndk_context` with a valid JavaVM and
        // global Application Context reference before running Rust extension code.
        let vm = unsafe { jni::JavaVM::from_raw(ctx.vm().cast()) }.ok()?;
        let mut env = vm.attach_current_thread().ok()?;
        let out = env.with_local_frame(32, |env| {
            let app_ctx = ManuallyDrop::new(unsafe { JObject::from_raw(ctx.context().cast()) });
            f(env, &app_ctx)
        });
        if env.exception_check().unwrap_or(false) {
            let _ = env.exception_clear();
            return None;
        }
        out.ok()
    }

    /// Loads `com.oarchat.fcm.OarChatFcmBridge` through the Application Context's
    /// `ClassLoader` so class resolution succeeds on native Rust threads attached via
    /// `vm.attach_current_thread()` (where JNI `FindClass` only searches the system boot
    /// ClassLoader and always throws `ClassNotFoundException` for APK/AAR classes).
    fn load_bridge_class<'local>(
        env: &mut JNIEnv<'local>,
        app_ctx: &JObject<'local>,
    ) -> Option<JClass<'local>> {
        if let Some(cached) = BRIDGE_CLASS_REF.get() {
            return env.new_local_ref(cached.as_obj()).ok().map(JClass::from);
        }
        if BRIDGE_CLASS_MISSING.load(Ordering::Acquire) {
            return None;
        }
        let loader = env
            .call_method(app_ctx, "getClassLoader", "()Ljava/lang/ClassLoader;", &[])
            .and_then(|v| v.l())
            .ok()?;
        if env.exception_check().unwrap_or(false) {
            let _ = env.exception_clear();
            return None;
        }
        if loader.is_null() {
            return None;
        }
        let cls_name = env.new_string(BRIDGE_CLASS_DOT).ok()?;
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
                if env.exception_check().unwrap_or(false) {
                    let _ = env.exception_clear();
                }
                BRIDGE_CLASS_MISSING.store(true, Ordering::Release);
                return None;
            }
        };
        if env.exception_check().unwrap_or(false) {
            let _ = env.exception_clear();
            BRIDGE_CLASS_MISSING.store(true, Ordering::Release);
            return None;
        }
        if cls_obj.is_null() {
            return None;
        }
        if let Ok(gref) = env.new_global_ref(&cls_obj) {
            let _ = BRIDGE_CLASS_REF.set(gref);
        }
        Some(JClass::from(cls_obj))
    }

    fn read_device_name(env: &mut JNIEnv<'_>, bridge_cls: &JClass<'_>) -> String {
        let res: jni::errors::Result<String> = (|| {
            let s_obj = env
                .call_static_method(
                    bridge_cls,
                    "getDeviceDisplayName",
                    "()Ljava/lang/String;",
                    &[],
                )?
                .l()?;
            if s_obj.is_null() {
                return Ok("Android".to_string());
            }
            Ok(String::from(env.get_string(&JString::from(s_obj))?))
        })();
        if env.exception_check().unwrap_or(false) {
            let _ = env.exception_clear();
        }
        res.unwrap_or_else(|_| "Android".to_string())
    }

    pub(super) fn init_and_fetch_token() -> bool {
        with_android_ctx(|env, app_ctx| {
            let Some(bridge_cls) = load_bridge_class(env, app_ctx) else {
                return Ok(false);
            };
            let ok = env
                .call_static_method(
                    &bridge_cls,
                    "initAndFetchToken",
                    "(Landroid/content/Context;)Z",
                    &[JValue::Object(app_ctx)],
                )?
                .z()?;
            Ok(ok)
        })
        .unwrap_or(false)
    }

    pub(super) fn read_cached_token_and_device_name() -> Option<(String, String)> {
        with_android_ctx(|env, app_ctx| {
            let Some(bridge_cls) = load_bridge_class(env, app_ctx) else {
                return Ok(None);
            };
            let tok_obj = env
                .call_static_method(
                    &bridge_cls,
                    "getCachedToken",
                    "(Landroid/content/Context;)Ljava/lang/String;",
                    &[JValue::Object(app_ctx)],
                )?
                .l()?;
            if tok_obj.is_null() {
                return Ok(None);
            }
            let tok = String::from(env.get_string(&JString::from(tok_obj))?);
            let name = read_device_name(env, &bridge_cls);
            Ok(Some((tok, name)))
        })
        .flatten()
    }

    /// JNI callback invoked by `com.oarchat.fcm.OarChatFcmBridge.nativeOnFcmToken(String)`.
    #[unsafe(no_mangle)]
    pub extern "system" fn Java_com_oarchat_fcm_OarChatFcmBridge_nativeOnFcmToken(
        mut env: JNIEnv<'_>,
        class: JClass<'_>,
        token: JString<'_>,
    ) {
        if token.is_null() {
            return;
        }
        let Ok(tok) = env.get_string(&token).map(String::from) else {
            if env.exception_check().unwrap_or(false) {
                let _ = env.exception_clear();
            }
            return;
        };
        let device_name = read_device_name(&mut env, &class);
        let _ = record_fcm_registration(tok, device_name);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parses_valid_and_rejects_invalid_push_deep_link_extras() {
        let ws = Uuid::new_v4();
        let ch = Uuid::new_v4();
        let msg = Uuid::new_v4();

        let full = parse_push_deep_link_extras(&json!({
            "workspace_id": ws.to_string(),
            "channel_id": ch.to_string(),
            "message_id": msg.to_string(),
            "google.sent_time": 1735100000000i64,
        }))
        .expect("valid full deep-link payload");
        assert_eq!(full.workspace_id, ws);
        assert_eq!(full.channel_id, ch);
        assert_eq!(full.support_session_id, None);
        assert_eq!(full.message_id, Some(msg));

        let sid = Uuid::new_v4();
        let support_link = parse_push_deep_link_extras(&json!({
            "target_kind": "support",
            "workspace_id": ws.to_string(),
            "support_session_id": sid.to_string(),
            "message_id": msg.to_string(),
        }))
        .expect("valid Live Support deep-link payload");
        assert_eq!(support_link.workspace_id, ws);
        assert!(support_link.channel_id.is_nil());
        assert_eq!(support_link.support_session_id, Some(sid));
        assert_eq!(support_link.message_id, Some(msg));

        let no_msg = parse_push_deep_link_extras(&json!({
            "workspace_id": ws.to_string(),
            "channel_id": ch.to_string(),
        }))
        .expect("channel-only deep-link payload");
        assert_eq!(no_msg.message_id, None);

        assert!(parse_push_deep_link_extras(&json!({ "workspace_id": ws.to_string() })).is_none());
        assert!(
            parse_push_deep_link_extras(&json!({
                "workspace_id": Uuid::nil().to_string(),
                "channel_id": ch.to_string(),
            }))
            .is_none()
        );
        assert!(parse_push_deep_link_extras(&json!("not-an-object")).is_none());
    }

    #[test]
    fn validates_and_records_fcm_token_registrations() {
        assert!(record_fcm_registration("short".into(), "Pixel".into()).is_none());
        assert!(
            record_fcm_registration("bad token with spaces 1234567890".into(), "Pixel".into())
                .is_none()
        );

        let reg = record_fcm_registration(
            "fcm_test_token_0123456789abcdef_ABCDEF".into(),
            "Google Pixel 9".into(),
        )
        .expect("valid FCM token accepted");
        assert_eq!(reg.platform, "android");
        assert_eq!(reg.provider, "fcm");
        assert_eq!(reg.bundle_id, "com.omachat.omachat_app");
        assert_eq!(reg.device_name, "Google Pixel 9");
        assert_eq!(current_android_fcm_registration(), Some(reg));
    }
}
