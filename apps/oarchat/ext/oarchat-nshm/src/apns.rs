//! Pure Rust Apple Push Notification service (APNs) integration for iOS (`oarchat-nshm`).
//!
//! - Installs `nsh-platform-ios`'s `on_application_event` delegate observer and
//!   `nsh-platform-apple`'s `ForeignNotificationHandler` on the main thread before
//!   `nsh_platform_ios::run_app` launches (via the app crate's `#[native_module]` entry),
//!   ensuring `ObservedAppDelegate` receives `didRegisterForRemoteNotificationsWithDeviceToken:`
//!   and cold-start APNs taps are never dropped.
//! - Encodes raw APNs device tokens to lowercase hex matching `backend/src/push.rs`.
//! - Auto-detects `sandbox` vs `production` from `embedded.mobileprovision` `aps-environment`
//!   (handling dev-provisioned release builds accurately) with a debug/release fallback for
//!   App Store / TestFlight / Simulator builds where the mobileprovision file is absent.
//! - Suppresses duplicate foreground APNs banners while OarChat's live WebSocket is active,
//!   and routes background/cold-start APNs tap payloads (`workspace_id`, `channel_id`,
//!   `message_id`) through `enqueue_push_deep_link` -> `next_push_deep_link()`.

use crate::fcm::{AsyncEventQueue, QueueNextFuture};
use serde::{Deserialize, Serialize};
use std::future::Future;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApnsDeviceRegistration {
    pub platform: &'static str,
    pub provider: &'static str,
    pub token: String,
    pub environment: String,
    pub bundle_id: String,
    pub device_name: String,
}

static IOS_WS_CONNECTED: AtomicBool = AtomicBool::new(false);

fn apns_token_queue() -> &'static Mutex<AsyncEventQueue<ApnsDeviceRegistration>> {
    static Q: OnceLock<Mutex<AsyncEventQueue<ApnsDeviceRegistration>>> = OnceLock::new();
    Q.get_or_init(|| Mutex::new(AsyncEventQueue::default()))
}

fn latest_apns_registration_slot() -> &'static Mutex<Option<ApnsDeviceRegistration>> {
    static SLOT: OnceLock<Mutex<Option<ApnsDeviceRegistration>>> = OnceLock::new();
    SLOT.get_or_init(|| Mutex::new(None))
}

/// Updates whether the live OarChat WebSocket is currently connected so iOS
/// foreground APNs presentation can suppress duplicate banners while WS is live
/// and still deliver remote push alerts if the socket is disconnected.
pub fn set_ios_ws_connected(connected: bool) {
    IOS_WS_CONNECTED.store(connected, Ordering::Release);
}

/// Returns whether the live OarChat WebSocket is currently marked connected.
pub fn is_ios_ws_connected() -> bool {
    IOS_WS_CONNECTED.load(Ordering::Acquire)
}

/// Encodes raw APNs device token bytes as lowercase hexadecimal.
/// Rejects tokens outside the backend-accepted `16..=256` byte range (`32..=512` hex chars).
pub fn encode_apns_token_hex(bytes: &[u8]) -> Option<String> {
    if !(16..=256).contains(&bytes.len()) {
        return None;
    }
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    Some(out)
}

/// Inspects raw bytes of an iOS `embedded.mobileprovision` file for the
/// `<key>aps-environment</key>` plist entry, mapping `"development"`/`"sandbox"`
/// to `"sandbox"` and `"production"` to `"production"`. Falls back to `"sandbox"`
/// for debug builds and `"production"` for release builds when absent (e.g. App Store
/// re-signed bundles where `embedded.mobileprovision` is stripped).
pub fn detect_apns_environment_from_mobileprovision(bytes: &[u8], is_debug: bool) -> &'static str {
    const KEY: &[u8] = b"<key>aps-environment</key>";
    const OPEN: &[u8] = b"<string>";
    const CLOSE: &[u8] = b"</string>";

    if let Some(key_pos) = bytes.windows(KEY.len()).position(|w| w == KEY) {
        let after_key = &bytes[key_pos + KEY.len()..];
        let bounded = &after_key[..after_key.len().min(256)];
        if let Some(open_pos) = bounded.windows(OPEN.len()).position(|w| w == OPEN) {
            let after_open = &bounded[open_pos + OPEN.len()..];
            if let Some(close_pos) = after_open.windows(CLOSE.len()).position(|w| w == CLOSE)
                && let Ok(val) = std::str::from_utf8(&after_open[..close_pos])
            {
                let norm = val.trim().to_ascii_lowercase();
                if norm == "development" || norm == "sandbox" {
                    return "sandbox";
                }
                if norm == "production" {
                    return "production";
                }
            }
        }
    }
    if is_debug { "sandbox" } else { "production" }
}

/// Records an incoming APNs registration token (from UIKit's
/// `didRegisterForRemoteNotificationsWithDeviceToken:`) and wakes any async
/// listener awaiting [`next_apns_registration`].
pub fn record_apns_registration(
    token_hex: String,
    environment: String,
    bundle_id: String,
    device_name: String,
) -> Option<ApnsDeviceRegistration> {
    let clean_token = token_hex.trim().to_ascii_lowercase();
    if !(32..=512).contains(&clean_token.len())
        || !clean_token.len().is_multiple_of(2)
        || !clean_token.bytes().all(|b| b.is_ascii_hexdigit())
    {
        return None;
    }
    let clean_env = match environment.trim().to_ascii_lowercase().as_str() {
        "sandbox" | "development" => "sandbox".to_string(),
        _ => "production".to_string(),
    };
    let clean_bundle = bundle_id
        .trim()
        .chars()
        .filter(|c| !c.is_control())
        .take(128)
        .collect::<String>();
    let clean_name = device_name
        .trim()
        .chars()
        .filter(|c| !c.is_control())
        .take(128)
        .collect::<String>();
    let reg = ApnsDeviceRegistration {
        platform: "ios",
        provider: "apns",
        token: clean_token,
        environment: clean_env,
        bundle_id: if clean_bundle.is_empty() {
            crate::LegacyUpgradeIdentifiers::IOS_BUNDLE_ID.to_string()
        } else {
            clean_bundle
        },
        device_name: if clean_name.is_empty() {
            "iOS".to_string()
        } else {
            clean_name
        },
    };
    *latest_apns_registration_slot()
        .lock()
        .unwrap_or_else(|e| e.into_inner()) = Some(reg.clone());
    let wakers = {
        let mut q = apns_token_queue().lock().unwrap_or_else(|e| e.into_inner());
        q.push_take_wakers(reg.clone())
    };
    for w in wakers {
        w.wake();
    }
    Some(reg)
}

/// Clears cached in-memory APNs registration & queued token events (used for clean test isolation).
pub fn clear_cached_apns_registration() {
    *latest_apns_registration_slot()
        .lock()
        .unwrap_or_else(|e| e.into_inner()) = None;
    apns_token_queue()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clear_items();
}

/// Returns the most recently acquired iOS APNs registration, if any.
pub fn current_ios_apns_registration() -> Option<ApnsDeviceRegistration> {
    latest_apns_registration_slot()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone()
}

/// Awaits the next iOS APNs device token registration or refresh event.
pub fn next_apns_registration() -> impl Future<Output = ApnsDeviceRegistration> + 'static {
    QueueNextFuture(apns_token_queue())
}

/// Installs iOS's UIKit application-delegate observer (`on_application_event`) and
/// `UNUserNotificationCenter` foreign notification handler (`set_foreign_handler`).
///
/// Must run on the iOS main thread BEFORE `nsh_platform_ios::run_app` launches
/// (invoked from the app crate's `#[native_module]` entry). Safe and idempotent to
/// call multiple times; no-op on non-iOS platforms.
pub fn install_ios_push_handlers() {
    #[cfg(target_os = "ios")]
    {
        ios_apns::install_handlers();
    }
}

/// Triggers `UIApplication.sharedApplication.registerForRemoteNotifications()` on
/// the iOS main thread so APNs delivers the device token to our delegate observer.
///
/// Returns `true` on iOS when dispatched; returns `false` on non-iOS platforms.
pub fn start_ios_apns_registration() -> bool {
    #[cfg(target_os = "ios")]
    {
        ios_apns::register_for_remote_notifications()
    }
    #[cfg(not(target_os = "ios"))]
    {
        false
    }
}

#[cfg(target_os = "ios")]
mod ios_apns {
    use super::{
        detect_apns_environment_from_mobileprovision, encode_apns_token_hex, is_ios_ws_connected,
        record_apns_registration,
    };
    use crate::fcm::{enqueue_push_deep_link, parse_push_deep_link_extras};
    use dispatch2::DispatchQueue;
    use nsh_platform_apple::notifications::{
        ForeignNotification, ForeignNotificationHandler, Presentation, set_foreign_handler,
    };
    use nsh_platform_ios::{ApplicationEvent, FetchResult, on_application_event};
    use objc2::rc::Retained;
    use objc2::runtime::{AnyClass, AnyObject};
    use objc2::{MainThreadMarker, msg_send};
    use std::ffi::{CStr, CString, c_char};
    use std::sync::atomic::{AtomicBool, Ordering};

    struct OarChatIosForeignNotificationHandler;

    impl ForeignNotificationHandler for OarChatIosForeignNotificationHandler {
        fn presentation(&self, _notification: &ForeignNotification) -> Presentation {
            if is_ios_ws_connected() {
                Presentation::default()
                    .banner(false)
                    .list(false)
                    .sound(false)
                    .badge(false)
            } else {
                Presentation::default()
            }
        }

        fn pressed(&self, notification: &ForeignNotification) {
            if let Some(target) = parse_push_deep_link_extras(&notification.user_info) {
                enqueue_push_deep_link(target);
            }
        }
    }

    unsafe fn nsstring_to_rust(obj: Option<Retained<AnyObject>>) -> Option<String> {
        let obj = obj?;
        let ptr: *const c_char = unsafe { msg_send![&*obj, UTF8String] };
        if ptr.is_null() {
            return None;
        }
        let s = unsafe { CStr::from_ptr(ptr) }
            .to_string_lossy()
            .into_owned();
        let trimmed = s.trim().to_string();
        (!trimmed.is_empty()).then_some(trimmed)
    }

    unsafe fn rust_to_nsstring(s: &str) -> Option<Retained<AnyObject>> {
        let c_str = CString::new(s).ok()?;
        let cls = AnyClass::get(c"NSString")?;
        unsafe { msg_send![cls, stringWithUTF8String: c_str.as_ptr()] }
    }

    fn read_bundle_id() -> String {
        unsafe {
            let Some(bundle_cls) = AnyClass::get(c"NSBundle") else {
                return crate::LegacyUpgradeIdentifiers::IOS_BUNDLE_ID.to_string();
            };
            let bundle: Option<Retained<AnyObject>> = msg_send![bundle_cls, mainBundle];
            let Some(bundle) = bundle else {
                return crate::LegacyUpgradeIdentifiers::IOS_BUNDLE_ID.to_string();
            };
            let bid_obj: Option<Retained<AnyObject>> = msg_send![&*bundle, bundleIdentifier];
            nsstring_to_rust(bid_obj)
                .unwrap_or_else(|| crate::LegacyUpgradeIdentifiers::IOS_BUNDLE_ID.to_string())
        }
    }

    fn read_apns_environment() -> &'static str {
        let is_debug = cfg!(debug_assertions);
        let provision_path: Option<String> = (|| unsafe {
            let bundle_cls = AnyClass::get(c"NSBundle")?;
            let bundle: Option<Retained<AnyObject>> = msg_send![bundle_cls, mainBundle];
            let bundle = bundle?;
            let name = rust_to_nsstring("embedded")?;
            let ext = rust_to_nsstring("mobileprovision")?;
            let path_obj: Option<Retained<AnyObject>> =
                msg_send![&*bundle, pathForResource: &*name, ofType: &*ext];
            nsstring_to_rust(path_obj)
        })();
        if let Some(path) = provision_path
            && let Ok(bytes) = std::fs::read(path)
        {
            return detect_apns_environment_from_mobileprovision(&bytes, is_debug);
        }
        if is_debug { "sandbox" } else { "production" }
    }

    fn read_device_name() -> String {
        unsafe {
            let Some(dev_cls) = AnyClass::get(c"UIDevice") else {
                return "iOS".to_string();
            };
            let dev: Option<Retained<AnyObject>> = msg_send![dev_cls, currentDevice];
            let Some(dev) = dev else {
                return "iOS".to_string();
            };
            let name_obj: Option<Retained<AnyObject>> = msg_send![&*dev, name];
            if let Some(name) = nsstring_to_rust(name_obj) {
                return name;
            }
            let model_obj: Option<Retained<AnyObject>> = msg_send![&*dev, model];
            nsstring_to_rust(model_obj).unwrap_or_else(|| "iOS".to_string())
        }
    }

    pub(super) fn install_handlers() {
        // Both `on_application_event` and `set_foreign_handler` require the UIKit main thread.
        if MainThreadMarker::new().is_none() {
            return;
        }
        static INSTALLED: AtomicBool = AtomicBool::new(false);
        if INSTALLED.swap(true, Ordering::SeqCst) {
            return;
        }
        on_application_event(|event| match event {
            ApplicationEvent::RegisteredForRemoteNotifications { device_token, .. } => {
                if let Some(token_hex) = encode_apns_token_hex(device_token) {
                    let env = read_apns_environment().to_string();
                    let bundle_id = read_bundle_id();
                    let device_name = read_device_name();
                    let _ = record_apns_registration(token_hex, env, bundle_id, device_name);
                }
            }
            ApplicationEvent::RemoteNotification { completion, .. } => {
                completion.set_result(FetchResult::NoData);
            }
            _ => {}
        });
        set_foreign_handler(OarChatIosForeignNotificationHandler);
    }

    pub(super) fn register_for_remote_notifications() -> bool {
        DispatchQueue::main().exec_async(|| unsafe {
            let Some(app_cls) = AnyClass::get(c"UIApplication") else {
                return;
            };
            let app: Option<Retained<AnyObject>> = msg_send![app_cls, sharedApplication];
            if let Some(app) = app {
                let _: () = msg_send![&*app, registerForRemoteNotifications];
            }
        });
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fcm::parse_push_deep_link_extras;
    use serde_json::json;
    use uuid::Uuid;

    #[test]
    fn encodes_valid_apns_device_token_bytes_and_rejects_invalid_lengths() {
        assert!(encode_apns_token_hex(&[0xab; 15]).is_none());
        assert!(encode_apns_token_hex(&[0xab; 257]).is_none());

        let raw: Vec<u8> = (0u8..32u8).collect();
        let hex = encode_apns_token_hex(&raw).expect("32-byte APNs token encodes");
        assert_eq!(hex.len(), 64);
        assert_eq!(
            hex,
            "000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f"
        );
    }

    #[test]
    fn detects_apns_environment_from_mobileprovision_with_binary_cms_wrapper() {
        let mut dev_profile = b"\x30\x82\xff\xfeCMS-BINARY-HEADER".to_vec();
        dev_profile.extend_from_slice(
            br#"<plist><dict><key>Entitlements</key><dict><key>aps-environment</key>
                <string>development</string></dict></dict></plist>"#,
        );
        // Even in release mode, a development provisioning profile must select sandbox!
        assert_eq!(
            detect_apns_environment_from_mobileprovision(&dev_profile, false),
            "sandbox"
        );

        let prod_profile = br#"<dict><key>aps-environment</key><string>production</string></dict>"#;
        assert_eq!(
            detect_apns_environment_from_mobileprovision(prod_profile, true),
            "production"
        );

        // Missing aps-environment falls back to build profile (App Store strips mobileprovision).
        assert_eq!(
            detect_apns_environment_from_mobileprovision(b"no-entitlement-here", true),
            "sandbox"
        );
        assert_eq!(
            detect_apns_environment_from_mobileprovision(b"no-entitlement-here", false),
            "production"
        );
    }

    #[test]
    fn validates_and_records_apns_registrations_and_parses_apns_deep_link_payload() {
        assert!(
            record_apns_registration("deadbeef".into(), "production".into(), "".into(), "".into())
                .is_none()
        );
        assert!(
            record_apns_registration(
                "zzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzz".into(),
                "production".into(),
                "".into(),
                "".into(),
            )
            .is_none()
        );

        let token = "A1B2C3D4E5F60718293A4B5C6D7E8F90A1B2C3D4E5F60718293A4B5C6D7E8F90";
        let reg = record_apns_registration(
            token.into(),
            "development".into(),
            "com.oarchat.app".into(),
            "iPhone 16 Pro".into(),
        )
        .expect("valid APNs token accepted");
        assert_eq!(reg.platform, "ios");
        assert_eq!(reg.provider, "apns");
        assert_eq!(reg.token, token.to_ascii_lowercase());
        assert_eq!(reg.environment, "sandbox");
        assert_eq!(reg.bundle_id, "com.oarchat.app");
        assert_eq!(reg.device_name, "iPhone 16 Pro");
        assert_eq!(current_ios_apns_registration(), Some(reg));

        // Verify backend `build_apns_payload` shape (`aps` dict + top-level UUID strings)
        // parses identically through `parse_push_deep_link_extras`.
        let ws = Uuid::new_v4();
        let ch = Uuid::new_v4();
        let msg = Uuid::new_v4();
        let target = parse_push_deep_link_extras(&json!({
            "aps": {
                "alert": { "title": "Alice", "body": "Hello" },
                "sound": "default",
                "badge": 3,
                "thread-id": ch.to_string(),
            },
            "workspace_id": ws.to_string(),
            "channel_id": ch.to_string(),
            "message_id": msg.to_string(),
        }))
        .expect("APNs userInfo deep-link parsed");
        assert_eq!(target.workspace_id, ws);
        assert_eq!(target.channel_id, ch);
        assert_eq!(target.message_id, Some(msg));
    }
}
