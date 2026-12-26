package com.oarchat.fcm;

import android.app.ActivityManager;
import android.app.KeyguardManager;
import android.app.Notification;
import android.app.NotificationManager;
import android.app.PendingIntent;
import android.content.Context;
import android.content.Intent;
import android.os.Build;
import android.os.PowerManager;
import android.util.Log;

import com.google.firebase.messaging.FirebaseMessagingService;
import com.google.firebase.messaging.RemoteMessage;

import java.util.List;
import java.util.Locale;
import java.util.Map;

/**
 * Receives Firebase Cloud Messaging token refreshes and incoming push messages.
 *
 * <p>Background notification messages sent by OarChat's backend (`notification` + `data`) are
 * rendered automatically by the Android system tray on channel {@link OarChatFcmBridge#CHANNEL_ID},
 * and tapping them launches `AppActivity` with `workspace_id`, `channel_id`, and `message_id`
 * extras handled by NSH's `ForeignNotificationHandler`.
 *
 * <p>Data-only messages (e.g. ID-Only Push Relay wake-ups) are presented here when the app is not
 * in the foreground, attaching the exact same intent extras for deep-link navigation.
 */
public final class OarChatFirebaseMessagingService extends FirebaseMessagingService {
    @Override
    public void onNewToken(String token) {
        super.onNewToken(token);
        OarChatFcmBridge.onTokenReceived(getApplicationContext(), token);
    }

    @Override
    public void onMessageReceived(RemoteMessage remoteMessage) {
        super.onMessageReceived(remoteMessage);
        if (remoteMessage == null) {
            return;
        }
        // When the app is already in the foreground, OarChat's live WebSocket drives unread state
        // and in-app notifications directly, avoiding duplicate OS banners.
        if (isAppInForeground(getApplicationContext())) {
            return;
        }
        Map<String, String> data = remoteMessage.getData();
        RemoteMessage.Notification notif = remoteMessage.getNotification();
        String title = notif != null && notif.getTitle() != null && !notif.getTitle().trim().isEmpty()
                ? notif.getTitle().trim()
                : nonEmpty(data != null ? data.get("title") : null, "OarChat");
        String defaultBody = Locale.getDefault().getLanguage().startsWith("zh")
                ? "\u4f60\u6709\u4e00\u6761\u65b0\u6d88\u606f"
                : "You have a new message";
        String body = notif != null && notif.getBody() != null && !notif.getBody().trim().isEmpty()
                ? notif.getBody().trim()
                : nonEmpty(data != null ? data.get("body") : null, defaultBody);

        showDeepLinkNotification(getApplicationContext(), title, body, data);
    }

    private static String nonEmpty(String value, String fallback) {
        return (value != null && !value.trim().isEmpty()) ? value.trim() : fallback;
    }

    private static boolean isAppInForeground(Context context) {
        try {
            PowerManager pm = (PowerManager) context.getSystemService(Context.POWER_SERVICE);
            if (pm != null && !pm.isInteractive()) {
                return false;
            }
            KeyguardManager km = (KeyguardManager) context.getSystemService(Context.KEYGUARD_SERVICE);
            if (km != null && km.isKeyguardLocked()) {
                return false;
            }
            ActivityManager am = (ActivityManager) context.getSystemService(Context.ACTIVITY_SERVICE);
            if (am == null) {
                return false;
            }
            List<ActivityManager.RunningAppProcessInfo> procs = am.getRunningAppProcesses();
            if (procs == null) {
                return false;
            }
            String pkg = context.getPackageName();
            for (ActivityManager.RunningAppProcessInfo p : procs) {
                if (p.importance == ActivityManager.RunningAppProcessInfo.IMPORTANCE_FOREGROUND
                        && pkg.equals(p.processName)) {
                    return true;
                }
            }
        } catch (Throwable ignored) {
        }
        return false;
    }

    @SuppressWarnings("deprecation")
    private static void showDeepLinkNotification(
            Context context,
            String title,
            String body,
            Map<String, String> data
    ) {
        OarChatFcmBridge.ensureNotificationChannel(context);
        NotificationManager nm =
                (NotificationManager) context.getSystemService(Context.NOTIFICATION_SERVICE);
        if (nm == null) {
            return;
        }
        Intent launch = context.getPackageManager().getLaunchIntentForPackage(context.getPackageName());
        if (launch == null) {
            return;
        }
        launch.addFlags(Intent.FLAG_ACTIVITY_CLEAR_TOP | Intent.FLAG_ACTIVITY_SINGLE_TOP);
        if (data != null) {
            for (String key : new String[]{
                    "workspace_id",
                    "channel_id",
                    "message_id",
                    "target_kind",
                    "support_session_id"
            }) {
                String v = data.get(key);
                if (v != null && !v.trim().isEmpty()) {
                    launch.putExtra(key, v.trim());
                }
            }
        }
        String tag = "oarchat_fcm";
        if (data != null) {
            String cid = data.get("channel_id");
            String sid = data.get("support_session_id");
            if (cid != null && !cid.trim().isEmpty()) {
                tag = cid.trim();
            } else if (sid != null && !sid.trim().isEmpty()) {
                tag = "support:" + sid.trim();
            }
        }
        int requestCode = (tag + ":" + (data != null ? data.get("message_id") : "")).hashCode();
        int flags = PendingIntent.FLAG_UPDATE_CURRENT;
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.M) {
            flags |= PendingIntent.FLAG_IMMUTABLE;
        }
        PendingIntent contentIntent = PendingIntent.getActivity(context, requestCode, launch, flags);

        Notification.Builder builder = Build.VERSION.SDK_INT >= Build.VERSION_CODES.O
                ? new Notification.Builder(context, OarChatFcmBridge.CHANNEL_ID)
                : new Notification.Builder(context).setPriority(Notification.PRIORITY_HIGH);

        int icon = context.getApplicationInfo().icon;
        builder.setSmallIcon(icon != 0 ? icon : android.R.drawable.ic_dialog_info)
                .setContentTitle(title)
                .setContentText(body)
                .setStyle(new Notification.BigTextStyle().bigText(body))
                .setAutoCancel(true)
                .setShowWhen(true)
                .setContentIntent(contentIntent);

        try {
            nm.notify(tag, 1001, builder.build());
        } catch (Throwable t) {
            Log.w(OarChatFcmBridge.TAG, "Failed to post FCM notification", t);
        }
    }
}
