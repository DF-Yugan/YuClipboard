package app.syncboard.ipc

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.net.Uri

/**
 * Shows a notification for a cloud push (mail, relayed phone notification) sent by the
 * shell daemon. The daemon cannot post notifications itself: MIUI drops `cmd notification`
 * posts, so it broadcasts here and the app posts with its own package.
 */
class CloudNotifyReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        val title = intent.getStringExtra("title")?.takeIf { it.isNotBlank() } ?: return
        val text = intent.getStringExtra("text").orEmpty()
        val code = intent.getStringExtra("code").orEmpty()
        runCatching {
            val nm = context.getSystemService(NotificationManager::class.java)
            nm.createNotificationChannel(
                NotificationChannel(CH, "云端通知", NotificationManager.IMPORTANCE_HIGH)
            )
            val b = Notification.Builder(context, CH)
                .setSmallIcon(app.syncboard.R.drawable.ic_tile)
                .setContentTitle(title.take(60))
                .setContentText(text.take(400))
                .setStyle(Notification.BigTextStyle().bigText(text.take(400)))
                .setAutoCancel(true)
                // This notification came from the relay itself; never upload it again.
                .addExtras(android.os.Bundle().apply { putBoolean("yuclip.internal", true) })
            if (code.isNotEmpty()) {
                // HyperOS 会丢弃后台进程的剪贴板写入，所以再给一个用户点一下就能复制的入口：
                // Activity 在前台，写入不会被拦。
                val copy = Intent(context, app.syncboard.ui.CopyCodeActivity::class.java)
                    .setData(Uri.parse("syncboard://copy?code=$code"))
                    .putExtra("code", code)
                b.addAction(
                    Notification.Action.Builder(
                        null, "复制验证码",
                        PendingIntent.getActivity(
                            context, code.hashCode(), copy,
                            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
                        ),
                    ).build(),
                )
            }
            nm.notify(title.hashCode(), b.build())
        }
    }

    private companion object {
        const val CH = "cloud"
    }
}
