package dev.cfcosta.heiko;

import android.Manifest;
import android.app.Activity;
import android.app.Notification;
import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.app.PendingIntent;
import android.content.Context;
import android.content.Intent;
import android.content.pm.PackageManager;
import android.os.Build;

/** Notifications from heiko's agents (ADR 0037): a note or a question one
 *  left, or one that spent its day. The phone hears of them while it is
 *  connected to the computer; there is no push for when it is not.
 *  Called from native threads, never the UI's. */
public final class HeikoNotices {
    private HeikoNotices() {}

    /** The channel agents' notices go to, which the person can mute in
     *  Android's settings. */
    private static final String CHANNEL = "agents";

    /** Asked once a run of the app, the first time a notice comes. */
    private static volatile boolean asked;

    private static final String TAP = "dev.cfcosta.heiko.tap";
    private static String opened;

    /** Never interpret an intent as a route. Rust resolves a matching
     *  live item after applying the paired computer's catalog. */
    public static synchronized void heard(Intent intent) {
        String token = intent == null ? null : intent.getStringExtra(TAP);
        if (token != null && token.length() == 64) opened = token;
    }

    public static synchronized String takeOpened() {
        String token = opened;
        opened = null;
        return token;
    }

    /** One banner per agent. Keep private names and note text in Heiko. */
    public static void show(Activity activity, String tag, String token) {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU
                && activity.checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS)
                != PackageManager.PERMISSION_GRANTED) {
            if (!asked) {
                asked = true;
                activity.runOnUiThread(() -> activity.requestPermissions(
                        new String[] {Manifest.permission.POST_NOTIFICATIONS}, 7));
            }
            return;
        }
        NotificationManager manager =
                (NotificationManager) activity.getSystemService(Context.NOTIFICATION_SERVICE);
        if (manager == null) return;
        manager.createNotificationChannel(new NotificationChannel(
                CHANNEL, "Agents", NotificationManager.IMPORTANCE_DEFAULT));
        Intent open = new Intent(activity, activity.getClass())
                .addFlags(Intent.FLAG_ACTIVITY_SINGLE_TOP)
                .setIdentifier(tag)
                .putExtra(TAP, token);
        PendingIntent tap = PendingIntent.getActivity(
                activity, 0, open,
                PendingIntent.FLAG_IMMUTABLE | PendingIntent.FLAG_UPDATE_CURRENT);
        Notification notice = new Notification.Builder(activity, CHANNEL)
                .setSmallIcon(android.R.drawable.stat_notify_chat)
                .setContentTitle("Heiko")
                .setContentText("An agent needs your attention.")
                .setVisibility(Notification.VISIBILITY_PRIVATE)
                .setContentIntent(tap)
                .setAutoCancel(true)
                .build();
        manager.notify(tag, 0, notice);
    }
}
