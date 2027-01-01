//! Native OS Keychain storage for the 256-bit E2EE Notebook Master Key and
//! Touch ID / Face ID (`LocalAuthentication.framework`) biometric unlock glue.
//!
//! Security boundary:
//! - The Notebook Master Key is NEVER written to plaintext SQLite or files on disk.
//! - ZERO global static RAM key cache exists: when the Notebook vault is locked,
//!   no copy of the 256-bit Master Key remains in process memory.
//! - On macOS / iOS, keys are stored strictly in the OS Keychain with
//!   `kSecAttrAccessibleWhenUnlockedThisDeviceOnly` (non-synchronizable) and
//!   biometric/user-presence access control where supported by entitlements.
//! - On Windows, keys use Windows Credential Manager (`CredWriteW` / `CredReadW`).
//! - On Linux, keys use `libsecret-1.so.0` (GNOME Keyring / KWallet).
//! - On Android, keys use `AndroidKeyStore`-backed AES-256-GCM encryption.
//! - On Web (`wasm32`) or environments without an OS Keychain, persistent storage
//!   returns `Err("os_keychain_unavailable")` and never falls back to RAM.

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use zeroize::{Zeroize, Zeroizing};

#[cfg(any(target_os = "linux", target_os = "android"))]
use base64::Engine as _;

fn test_notebook_key_map() -> &'static Mutex<HashMap<String, Zeroizing<[u8; 32]>>> {
    static MAP: OnceLock<Mutex<HashMap<String, Zeroizing<[u8; 32]>>>> = OnceLock::new();
    MAP.get_or_init(|| Mutex::new(HashMap::new()))
}

fn account_key(scope: &str) -> String {
    let clean: String = scope
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
        .take(96)
        .collect();
    format!("oarchat.notebook.mk.v1.{clean}")
}

/// Persists the 32-byte Notebook Master Key in the host OS credential vault.
/// Returns `Err` when no real OS Keychain is available (never fakes persistence in RAM).
pub fn save_notebook_master_key(scope: &str, key: &[u8; 32]) -> Result<(), String> {
    let acct = account_key(scope);
    if crate::is_in_memory_credential_test_mode() {
        test_notebook_key_map()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(acct, Zeroizing::new(*key));
        return Ok(());
    }

    #[cfg(any(target_os = "macos", target_os = "ios"))]
    {
        if !crate::PlatformCredentialStore::os_keychain_enabled() {
            return Err("os_keychain_disabled".to_string());
        }
        apple_keychain_write(&acct, key)
    }

    #[cfg(target_os = "windows")]
    {
        windows_cred_write(&acct, key)
    }

    #[cfg(target_os = "linux")]
    {
        if !crate::linux_libsecret::is_available() {
            return Err("libsecret_unavailable".to_string());
        }
        let mut encoded = base64::engine::general_purpose::STANDARD.encode(key);
        let res = crate::linux_libsecret::store(&acct, &encoded);
        encoded.zeroize();
        res
    }

    #[cfg(target_os = "android")]
    {
        if !crate::android_keystore::is_available() {
            return Err("android_keystore_unavailable".to_string());
        }
        let mut encoded = base64::engine::general_purpose::STANDARD.encode(key);
        let res = crate::android_keystore::write(&acct, &encoded);
        encoded.zeroize();
        res
    }

    #[cfg(not(any(
        target_os = "macos",
        target_os = "ios",
        target_os = "windows",
        target_os = "linux",
        target_os = "android"
    )))]
    {
        let _ = (&acct, key);
        Err("os_keychain_unavailable".to_string())
    }
}

/// Loads the 32-byte Notebook Master Key directly from the host OS credential
/// vault without caching any copy in static RAM.
pub fn load_notebook_master_key(scope: &str) -> Result<Option<[u8; 32]>, String> {
    let acct = account_key(scope);
    if crate::is_in_memory_credential_test_mode() {
        return Ok(test_notebook_key_map()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&acct)
            .map(|k| **k));
    }

    #[cfg(any(target_os = "macos", target_os = "ios"))]
    {
        if !crate::PlatformCredentialStore::os_keychain_enabled() {
            return Ok(None);
        }
        apple_keychain_read(&acct)
    }

    #[cfg(target_os = "windows")]
    {
        windows_cred_read(&acct)
    }

    #[cfg(target_os = "linux")]
    {
        if !crate::linux_libsecret::is_available() {
            return Ok(None);
        }
        let Some(mut encoded) = crate::linux_libsecret::lookup(&acct)? else {
            return Ok(None);
        };
        let dec = base64::engine::general_purpose::STANDARD.decode(encoded.trim());
        encoded.zeroize();
        let mut raw = dec.map_err(|e| e.to_string())?;
        if raw.len() != 32 {
            raw.zeroize();
            return Ok(None);
        }
        let mut arr = [0u8; 32];
        arr.copy_from_slice(&raw);
        raw.zeroize();
        Ok(Some(arr))
    }

    #[cfg(target_os = "android")]
    {
        if !crate::android_keystore::is_available() {
            return Ok(None);
        }
        let Some(mut encoded) = crate::android_keystore::read(&acct)? else {
            return Ok(None);
        };
        let dec = base64::engine::general_purpose::STANDARD.decode(encoded.trim());
        encoded.zeroize();
        let mut raw = dec.map_err(|e| e.to_string())?;
        if raw.len() != 32 {
            raw.zeroize();
            return Ok(None);
        }
        let mut arr = [0u8; 32];
        arr.copy_from_slice(&raw);
        raw.zeroize();
        Ok(Some(arr))
    }

    #[cfg(not(any(
        target_os = "macos",
        target_os = "ios",
        target_os = "windows",
        target_os = "linux",
        target_os = "android"
    )))]
    {
        let _ = acct;
        Ok(None)
    }
}

/// Checks whether a persisted 32-byte Master Key exists in the OS credential
/// vault for `scope` and immediately zeroizes any temporary buffer so no key
/// material stays in RAM while locked.
pub fn has_saved_notebook_master_key(scope: &str) -> bool {
    let acct = account_key(scope);
    if crate::is_in_memory_credential_test_mode() {
        return test_notebook_key_map()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .contains_key(&acct);
    }
    #[cfg(target_os = "ios")]
    {
        if !crate::PlatformCredentialStore::os_keychain_enabled() {
            return false;
        }
        return apple_keychain_exists_no_ui(&acct);
    }
    #[cfg(not(target_os = "ios"))]
    {
        let _ = acct;
        match load_notebook_master_key(scope) {
            Ok(Some(mut key)) => {
                key.zeroize();
                true
            }
            _ => false,
        }
    }
}

pub fn clear_notebook_master_key(scope: &str) {
    let acct = account_key(scope);
    if crate::is_in_memory_credential_test_mode() {
        test_notebook_key_map()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&acct);
        return;
    }

    #[cfg(any(target_os = "macos", target_os = "ios"))]
    {
        if crate::PlatformCredentialStore::os_keychain_enabled() {
            apple_keychain_delete(&acct);
        }
    }

    #[cfg(target_os = "windows")]
    {
        windows_cred_delete(&acct);
    }

    #[cfg(target_os = "linux")]
    {
        if crate::linux_libsecret::is_available() {
            let _ = crate::linux_libsecret::clear(&acct);
        }
    }

    #[cfg(target_os = "android")]
    {
        if crate::android_keystore::is_available() {
            let _ = crate::android_keystore::remove(&acct);
        }
    }

    #[cfg(not(any(
        target_os = "macos",
        target_os = "ios",
        target_os = "windows",
        target_os = "linux",
        target_os = "android"
    )))]
    {
        let _ = acct;
    }
}

/// No-op retained for call-site compatibility: no static RAM key map exists.
pub fn clear_all_ram_notebook_keys() {}

/// Returns true ONLY when the host OS supports verified local biometric /
/// device-owner authentication (Touch ID / Face ID on Apple platforms) and the
/// OS Keychain is enabled.
pub fn is_biometric_available() -> bool {
    if crate::is_in_memory_credential_test_mode() {
        return false;
    }
    #[cfg(any(target_os = "macos", target_os = "ios"))]
    {
        crate::PlatformCredentialStore::os_keychain_enabled() && apple_biometrics::is_available()
    }
    #[cfg(not(any(target_os = "macos", target_os = "ios")))]
    {
        false
    }
}

/// Prompts Touch ID / Face ID (`LocalAuthentication.framework`) on Apple
/// platforms and invokes `on_done` once authentication resolves. Always fails
/// closed (`Err("biometrics_unavailable")`) on unsupported platforms.
pub fn authenticate_biometrics(
    reason: &str,
    on_done: impl FnOnce(Result<(), String>) + Send + 'static,
) {
    #[cfg(any(target_os = "macos", target_os = "ios"))]
    {
        apple_biometrics::evaluate(reason, on_done);
    }
    #[cfg(not(any(target_os = "macos", target_os = "ios")))]
    {
        let _ = reason;
        on_done(Err("biometrics_unavailable".to_string()));
    }
}

#[cfg(any(target_os = "macos", target_os = "ios"))]
fn apple_keychain_service() -> &'static str {
    if cfg!(target_os = "macos") {
        crate::LegacyUpgradeIdentifiers::MACOS_BUNDLE_ID
    } else {
        crate::LegacyUpgradeIdentifiers::IOS_BUNDLE_ID
    }
}

#[cfg(target_os = "ios")]
fn apple_keychain_write(acct: &str, key: &[u8; 32]) -> Result<(), String> {
    use security_framework::access_control::{ProtectionMode, SecAccessControl};
    use security_framework::passwords::{PasswordOptions, set_generic_password_options};

    // SecAccessControlCreateFlags:
    // - kSecAccessControlUserPresence = 1 << 0
    // - kSecAccessControlBiometryCurrentSet = 1 << 3
    const K_SEC_ACCESS_CONTROL_USER_PRESENCE: usize = 1 << 0;
    const K_SEC_ACCESS_CONTROL_BIOMETRY_CURRENT_SET: usize = 1 << 3;

    let service = apple_keychain_service();
    let build_ios_acl_opts = || -> Result<PasswordOptions, String> {
        let acl = SecAccessControl::create_with_protection(
            Some(ProtectionMode::AccessibleWhenUnlockedThisDeviceOnly),
            K_SEC_ACCESS_CONTROL_BIOMETRY_CURRENT_SET,
        )
        .or_else(|_| {
            SecAccessControl::create_with_protection(
                Some(ProtectionMode::AccessibleWhenUnlockedThisDeviceOnly),
                K_SEC_ACCESS_CONTROL_USER_PRESENCE,
            )
        })
        .map_err(|e| e.to_string())?;
        let mut opts = PasswordOptions::new_generic_password(service, acct);
        opts.set_access_synchronized(Some(false));
        opts.set_access_control(acl);
        Ok(opts)
    };

    // Note: `security-framework`'s `set_generic_password_options` catches
    // `errSecDuplicateItem` (-25299) internally and retries `SecItemUpdate`
    // using the same query dictionary. Because `kSecAttrAccessControl` is not
    // valid in a `SecItemUpdate` search query on iOS, updating an existing item
    // fails with `errSecParam` (-50) or `errSecItemNotFound` (-25300) instead
    // of surfacing -25299. Delete the prior item and re-add with the exact
    // `AccessibleWhenUnlockedThisDeviceOnly` + BiometryCurrentSet ACL (upgrading
    // any legacy plain entry as well), and never silently downgrade to a
    // backup-migratable ACL.
    match set_generic_password_options(key, build_ios_acl_opts()?) {
        Ok(()) => Ok(()),
        Err(e) if matches!(e.code(), -25299 | -25300 | -50) => {
            apple_keychain_delete(acct);
            set_generic_password_options(key, build_ios_acl_opts()?).map_err(|err| err.to_string())
        }
        Err(e) => Err(e.to_string()),
    }
}

/// Checks whether a Keychain entry exists for `acct` on iOS WITHOUT triggering a
/// Face ID / Touch ID prompt by passing `kSecUseAuthenticationUI = kSecUseAuthenticationUIFail`
/// and treating `errSecInteractionNotAllowed (-25308)` as `true`.
#[cfg(target_os = "ios")]
fn apple_keychain_exists_no_ui(acct: &str) -> bool {
    use std::ffi::c_void;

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
        fn CFDictionaryCreate(
            allocator: *const c_void,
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
        static kSecUseAuthenticationUI: *const c_void;
        static kSecUseAuthenticationUIFail: *const c_void;
        fn SecItemCopyMatching(query: *const c_void, result: *mut *const c_void) -> i32;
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
    const ERR_SEC_SUCCESS: i32 = 0;
    const ERR_SEC_INTERACTION_NOT_ALLOWED: i32 = -25308;

    let service = apple_keychain_service();
    unsafe {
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
        let _g_svc = CfDrop(svc_cf);
        let _g_acct = CfDrop(acct_cf);
        if svc_cf.is_null() || acct_cf.is_null() {
            return false;
        }
        let kcb = (&raw const kCFTypeDictionaryKeyCallBacks).cast();
        let vcb = (&raw const kCFTypeDictionaryValueCallBacks).cast();
        let keys = [
            kSecClass,
            kSecAttrService,
            kSecAttrAccount,
            kSecAttrSynchronizable,
            kSecUseAuthenticationUI,
        ];
        let vals = [
            kSecClassGenericPassword,
            svc_cf,
            acct_cf,
            kCFBooleanFalse,
            kSecUseAuthenticationUIFail,
        ];
        let query = CFDictionaryCreate(
            std::ptr::null(),
            keys.as_ptr(),
            vals.as_ptr(),
            keys.len() as isize,
            kcb,
            vcb,
        );
        let _g_q = CfDrop(query);
        if query.is_null() {
            return false;
        }
        let status = SecItemCopyMatching(query, std::ptr::null_mut());
        matches!(status, ERR_SEC_SUCCESS | ERR_SEC_INTERACTION_NOT_ALLOWED)
    }
}

#[cfg(target_os = "macos")]
fn apple_keychain_write(acct: &str, key: &[u8; 32]) -> Result<(), String> {
    use security_framework::passwords::{PasswordOptions, set_generic_password_options};

    let service = apple_keychain_service();
    let build_macos_opts = || {
        let mut opts = PasswordOptions::new_generic_password(service, acct);
        opts.set_access_synchronized(Some(false));
        opts
    };

    // macOS legacy login keychains do not require `SecAccessControl` (which
    // needs Data Protection Keychain entitlements). Without `kSecAttrAccessControl`
    // in the query, `set_generic_password_options` updates existing items in
    // place; only delete-and-readd if a legacy item with differing attributes
    // causes a duplicate/mismatch error.
    match set_generic_password_options(key, build_macos_opts()) {
        Ok(()) => Ok(()),
        Err(e) if matches!(e.code(), -25299 | -25300 | -50) => {
            apple_keychain_delete(acct);
            set_generic_password_options(key, build_macos_opts()).map_err(|err| err.to_string())
        }
        Err(e) => Err(e.to_string()),
    }
}

#[cfg(any(target_os = "macos", target_os = "ios"))]
fn apple_keychain_read(acct: &str) -> Result<Option<[u8; 32]>, String> {
    use security_framework::passwords::{PasswordOptions, generic_password};

    let service = apple_keychain_service();
    let mut opts = PasswordOptions::new_generic_password(service, acct);
    opts.set_access_synchronized(Some(false));
    match generic_password(opts) {
        Ok(mut bytes) => {
            if bytes.len() == 32 {
                let mut arr = [0u8; 32];
                arr.copy_from_slice(&bytes);
                bytes.zeroize();
                Ok(Some(arr))
            } else {
                bytes.zeroize();
                Ok(None)
            }
        }
        Err(e) if e.code() == -25300 => Ok(None),
        Err(e) => Err(e.to_string()),
    }
}

#[cfg(any(target_os = "macos", target_os = "ios"))]
fn apple_keychain_delete(acct: &str) {
    use security_framework::passwords::{PasswordOptions, delete_generic_password_options};

    let service = apple_keychain_service();
    let mut opts = PasswordOptions::new_generic_password(service, acct);
    opts.set_access_synchronized(Some(false));
    let _ = delete_generic_password_options(opts);
    // Also clean any legacy default-sync item created by older builds.
    let _ = security_framework::passwords::delete_generic_password(service, acct);
}

#[cfg(any(target_os = "macos", target_os = "ios"))]
mod apple_biometrics {
    use block2::RcBlock;
    use objc2::msg_send;
    use objc2::rc::{Retained, autoreleasepool};
    use objc2::runtime::{AnyClass, AnyObject, Bool};
    use std::ffi::CString;
    use std::ptr::{self, NonNull};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex};

    static BIOMETRIC_EVAL_IN_FLIGHT: AtomicBool = AtomicBool::new(false);

    struct BiometricLockGuard;
    impl Drop for BiometricLockGuard {
        fn drop(&mut self) {
            BIOMETRIC_EVAL_IN_FLIGHT.store(false, Ordering::Release);
        }
    }

    #[link(name = "LocalAuthentication", kind = "framework")]
    unsafe extern "C" {}

    const LA_POLICY_BIOMETRICS: isize = 1;
    const LA_POLICY_DEVICE_OWNER: isize = 2;

    struct RetainedObj(NonNull<AnyObject>);
    unsafe impl Send for RetainedObj {}
    unsafe impl Sync for RetainedObj {}
    impl Drop for RetainedObj {
        fn drop(&mut self) {
            autoreleasepool(|_| unsafe {
                let _ = Retained::from_raw(self.0.as_ptr());
            });
        }
    }

    pub fn is_available() -> bool {
        autoreleasepool(|_| unsafe {
            let Some(cls) = AnyClass::get(c"LAContext") else {
                return false;
            };
            let Some(ctx): Option<Retained<AnyObject>> = msg_send![cls, new] else {
                return false;
            };
            let mut err: *mut AnyObject = ptr::null_mut();
            let bio: Bool =
                msg_send![&*ctx, canEvaluatePolicy: LA_POLICY_BIOMETRICS, error: &mut err];
            if bio.as_bool() {
                return true;
            }
            err = ptr::null_mut();
            let dev: Bool =
                msg_send![&*ctx, canEvaluatePolicy: LA_POLICY_DEVICE_OWNER, error: &mut err];
            dev.as_bool()
        })
    }

    type DoneCallback = Arc<Mutex<Option<Box<dyn FnOnce(Result<(), String>) + Send + 'static>>>>;

    pub fn evaluate(reason: &str, on_done: impl FnOnce(Result<(), String>) + Send + 'static) {
        if BIOMETRIC_EVAL_IN_FLIGHT
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            on_done(Err("biometrics_cancelled".to_string()));
            return;
        }
        let lock_guard = BiometricLockGuard;
        let cb: DoneCallback = Arc::new(Mutex::new(Some(Box::new(on_done))));
        let reason_trimmed = reason.trim();
        let reason_owned = if reason_trimmed.is_empty() {
            "Unlock Notebook".to_string()
        } else {
            reason_trimmed.to_string()
        };

        dispatch2::DispatchQueue::main().exec_async(move || {
            let lock_guard = lock_guard;
            autoreleasepool(|_| {
                let finish = |res: Result<(), String>| {
                    if let Some(f) = cb.lock().unwrap_or_else(|e| e.into_inner()).take() {
                        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
                            f(res);
                        }));
                    }
                };
                let reason_c = CString::new(reason_owned)
                    .unwrap_or_else(|_| CString::new("Unlock Notebook").unwrap());
                unsafe {
                    let Some(la_cls) = AnyClass::get(c"LAContext") else {
                        finish(Err("biometrics_unavailable".to_string()));
                        return;
                    };
                    let Some(ns_str_cls) = AnyClass::get(c"NSString") else {
                        finish(Err("biometrics_unavailable".to_string()));
                        return;
                    };
                    let Some(ctx): Option<Retained<AnyObject>> = msg_send![la_cls, new] else {
                        finish(Err("biometrics_unavailable".to_string()));
                        return;
                    };
                    let mut can_err: *mut AnyObject = ptr::null_mut();
                    let can_dev: Bool = msg_send![
                        &*ctx,
                        canEvaluatePolicy: LA_POLICY_DEVICE_OWNER,
                        error: &mut can_err
                    ];
                    let policy = if can_dev.as_bool() {
                        LA_POLICY_DEVICE_OWNER
                    } else {
                        can_err = ptr::null_mut();
                        let can_bio: Bool = msg_send![
                            &*ctx,
                            canEvaluatePolicy: LA_POLICY_BIOMETRICS,
                            error: &mut can_err
                        ];
                        if can_bio.as_bool() {
                            LA_POLICY_BIOMETRICS
                        } else {
                            finish(Err("biometrics_unavailable".to_string()));
                            return;
                        }
                    };
                    let Some(ns_reason): Option<Retained<AnyObject>> =
                        msg_send![ns_str_cls, stringWithUTF8String: reason_c.as_ptr()]
                    else {
                        finish(Err("biometrics_unavailable".to_string()));
                        return;
                    };

                    let raw_ctx = Retained::into_raw(ctx);
                    let Some(nn_ctx) = NonNull::new(raw_ctx) else {
                        finish(Err("biometrics_unavailable".to_string()));
                        return;
                    };
                    let ctx_guard = RetainedObj(nn_ctx);
                    let cb_reply = Arc::clone(&cb);
                    let lock_slot = Mutex::new(Some(lock_guard));
                    let block = RcBlock::new(move |success: Bool, _error: *mut AnyObject| {
                        let _keep_ctx_alive = &ctx_guard;
                        let _release_lock =
                            lock_slot.lock().unwrap_or_else(|e| e.into_inner()).take();
                        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                            if let Some(f) =
                                cb_reply.lock().unwrap_or_else(|e| e.into_inner()).take()
                            {
                                if success.as_bool() {
                                    f(Ok(()));
                                } else {
                                    f(Err("biometrics_cancelled".to_string()));
                                }
                            }
                        }));
                    });
                    let _: () = msg_send![
                        raw_ctx,
                        evaluatePolicy: policy,
                        localizedReason: &*ns_reason,
                        reply: &*block
                    ];
                }
            });
        });
    }
}

#[cfg(target_os = "windows")]
fn windows_cred_target(acct: &str) -> Vec<u16> {
    format!("OarChat/{acct}\0").encode_utf16().collect()
}

#[cfg(target_os = "windows")]
fn windows_cred_write(acct: &str, key: &[u8; 32]) -> Result<(), String> {
    use windows_sys::Win32::Security::Credentials::{
        CRED_PERSIST_LOCAL_MACHINE, CRED_TYPE_GENERIC, CREDENTIALW, CredWriteW,
    };
    let mut target = windows_cred_target(acct);
    let mut blob = key.to_vec();
    let cred = CREDENTIALW {
        Flags: 0,
        Type: CRED_TYPE_GENERIC,
        TargetName: target.as_mut_ptr(),
        Comment: std::ptr::null_mut(),
        LastWritten: Default::default(),
        CredentialBlobSize: blob.len() as u32,
        CredentialBlob: blob.as_mut_ptr(),
        Persist: CRED_PERSIST_LOCAL_MACHINE,
        AttributeCount: 0,
        Attributes: std::ptr::null_mut(),
        TargetAlias: std::ptr::null_mut(),
        UserName: std::ptr::null_mut(),
    };
    let ok = unsafe { CredWriteW(&cred, 0) };
    blob.zeroize();
    if ok == 0 {
        Err("windows CredWriteW failed".to_string())
    } else {
        Ok(())
    }
}

#[cfg(target_os = "windows")]
fn windows_cred_read(acct: &str) -> Result<Option<[u8; 32]>, String> {
    use windows_sys::Win32::Foundation::{ERROR_NOT_FOUND, GetLastError};
    use windows_sys::Win32::Security::Credentials::{
        CRED_TYPE_GENERIC, CREDENTIALW, CredFree, CredReadW,
    };
    let target = windows_cred_target(acct);
    let mut ptr_cred: *mut CREDENTIALW = std::ptr::null_mut();
    let ok = unsafe { CredReadW(target.as_ptr(), CRED_TYPE_GENERIC, 0, &mut ptr_cred) };
    if ok == 0 || ptr_cred.is_null() {
        let code = unsafe { GetLastError() };
        return if code == ERROR_NOT_FOUND {
            Ok(None)
        } else {
            Err(format!("windows CredReadW failed ({code})"))
        };
    }
    let out = unsafe {
        let c = &*ptr_cred;
        let res = if c.CredentialBlobSize == 32 && !c.CredentialBlob.is_null() {
            let slice = std::slice::from_raw_parts(c.CredentialBlob, 32);
            let mut arr = [0u8; 32];
            arr.copy_from_slice(slice);
            Some(arr)
        } else {
            None
        };
        CredFree(ptr_cred as *const _);
        res
    };
    Ok(out)
}

#[cfg(target_os = "windows")]
fn windows_cred_delete(acct: &str) {
    use windows_sys::Win32::Security::Credentials::{CRED_TYPE_GENERIC, CredDeleteW};
    let target = windows_cred_target(acct);
    unsafe {
        CredDeleteW(target.as_ptr(), CRED_TYPE_GENERIC, 0);
    }
}
