package com.oarchat.fcm;

import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.content.Context;
import android.content.SharedPreferences;
import android.os.Build;
import android.util.Log;

import com.google.firebase.FirebaseApp;
import com.google.firebase.messaging.FirebaseMessaging;

/**
 * Minimal JNI bridge connecting Firebase Cloud Messaging (FCM) to OarChat's Pure Rust
 * NSH native module (`oarchat-nshm`).
 *
 * <p>Package `com.oarchat.fcm` intentionally contains no underscores so JNI symbol
 * names stay exact (`Java_com_oarchat_fcm_OarChatFcmBridge_nativeOnFcmToken`).
 */
public final class OarChatFcmBridge {
    static final String TAG = "OarChatFCM";
    static final String CHANNEL_ID = "oarchat_messages";
    private static final String CHANNEL_NAME = "OarChat Messages";
    private static final String PREFS_NAME = "oarchat_fcm_bridge";
    private static final String KEY_TOKEN = "fcm_token";

    private OarChatFcmBridge() {}

    /** Creates the high-importance Android 8+ notification channel used by FCM alerts. */
    public static void ensureNotificationChannel(Context context) {
        if (context == null || Build.VERSION.SDK_INT < Build.VERSION_CODES.O) {
            return;
        }
        try {
            NotificationManager nm =
                    (NotificationManager) context.getSystemService(Context.NOTIFICATION_SERVICE);
            if (nm == null) {
                return;
            }
            if (nm.getNotificationChannel(CHANNEL_ID) == null) {
                NotificationChannel channel = new NotificationChannel(
                        CHANNEL_ID,
                        CHANNEL_NAME,
                        NotificationManager.IMPORTANCE_HIGH
                );
                channel.enableVibration(true);
                channel.setShowBadge(true);
                nm.createNotificationChannel(channel);
            }
        } catch (Throwable t) {
            Log.w(TAG, "Failed to create FCM notification channel", t);
        }
    }

    /**
     * Initializes FirebaseApp (if configured via `oarchat-google-services.aar` resources),
     * ensures the notification channel exists, and fetches the active FCM registration token.
     *
     * @return {@code true} if Firebase initialized and token fetch started; {@code false} when
     *     Firebase configuration is absent or Play Services is unavailable.
     */
    public static boolean initAndFetchToken(Context context) {
        if (context == null) {
            return false;
        }
        final Context appCtx = context.getApplicationContext();
        ensureNotificationChannel(appCtx);
        try {
            if (FirebaseApp.getApps(appCtx).isEmpty()) {
                FirebaseApp app = FirebaseApp.initializeApp(appCtx);
                if (app == null) {
                    Log.w(TAG, "FirebaseApp.initializeApp returned null (missing google-services resources)");
                    return false;
                }
            }
            String cached = getCachedToken(appCtx);
            if (cached != null && !cached.isEmpty()) {
                dispatchTokenToNative(cached);
            }
            FirebaseMessaging.getInstance().getToken().addOnCompleteListener(task -> {
                if (!task.isSuccessful()) {
                    Log.w(TAG, "Fetching FCM registration token failed", task.getException());
                    return;
                }
                String token = task.getResult();
                if (token != null && !token.trim().isEmpty()) {
                    onTokenReceived(appCtx, token.trim());
                }
            });
            return true;
        } catch (Throwable t) {
            Log.w(TAG, "FCM initialization unavailable", t);
            return false;
        }
    }

    /** Persists a newly acquired/rotated FCM token and forwards it to Rust if loaded. */
    static void onTokenReceived(Context context, String token) {
        if (token == null || token.trim().isEmpty()) {
            return;
        }
        String clean = token.trim();
        if (context != null) {
            try {
                SharedPreferences prefs =
                        context.getApplicationContext().getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE);
                prefs.edit().putString(KEY_TOKEN, clean).apply();
            } catch (Throwable t) {
                Log.w(TAG, "Failed to cache FCM token", t);
            }
        }
        dispatchTokenToNative(clean);
    }

    /** Returns the most recently cached FCM registration token, or {@code null} if none. */
    public static String getCachedToken(Context context) {
        if (context == null) {
            return null;
        }
        try {
            SharedPreferences prefs =
                    context.getApplicationContext().getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE);
            String token = prefs.getString(KEY_TOKEN, null);
            return (token == null || token.trim().isEmpty()) ? null : token.trim();
        } catch (Throwable t) {
            return null;
        }
    }

    /** Returns a human-readable Android device label (e.g. "Google Pixel 9"). */
    public static String getDeviceDisplayName() {
        String manufacturer = Build.MANUFACTURER == null ? "" : Build.MANUFACTURER.trim();
        String model = Build.MODEL == null ? "" : Build.MODEL.trim();
        if (model.isEmpty()) {
            return manufacturer.isEmpty() ? "Android" : manufacturer;
        }
        if (manufacturer.isEmpty() || model.toLowerCase().startsWith(manufacturer.toLowerCase())) {
            return model;
        }
        return manufacturer + " " + model;
    }

    /** Safely invokes the Rust JNI callback (no-op if `libnsh.so` is not loaded in this process). */
    static void dispatchTokenToNative(String token) {
        if (token == null || token.isEmpty()) {
            return;
        }
        try {
            nativeOnFcmToken(token);
        } catch (UnsatisfiedLinkError ignored) {
            // Expected when FirebaseMessagingService runs in a background process before
            // `AppActivity` loads `libnsh.so`; the token stays cached in SharedPreferences
            // and is synced on next launch.
        } catch (Throwable t) {
            Log.w(TAG, "nativeOnFcmToken callback failed", t);
        }
    }

    private static native void nativeOnFcmToken(String token);
}
