package app.syncboard.ipc

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent

/**
 * Shows a notification for a cloud push (mail, relayed phone notification) sent by the
 * shell daemon. The daemon cannot post notifications itself: MIUI drops `cmd notification`
 * posts, so it broadcasts here and the app posts with its own package.
 */
class CloudNotifyReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        val title = intent.getStringExtra("title")?.takeIf { it.isNotBlank() } ?: return
        val text = intent.getStringExtra("text").orEmpty()
        runCatching {
            val nm = context.getSystemService(NotificationManager::class.java)
            nm.createNotificationChannel(
                NotificationChannel(CH, "云端通知", NotificationManager.IMPORTANCE_HIGH)
            )
            val n = Notification.Builder(context, CH)
                .setSmallIcon(app.syncboard.R.drawable.ic_tile)
                .setContentTitle(title.take(60))
                .setContentText(text.take(400))
                .setStyle(Notification.BigTextStyle().bigText(text.take(400)))
                .setAutoCancel(true)
                .build()
            nm.notify(title.hashCode(), n)
        }
    }

    private companion object {
        const val CH = "cloud"
    }
}
