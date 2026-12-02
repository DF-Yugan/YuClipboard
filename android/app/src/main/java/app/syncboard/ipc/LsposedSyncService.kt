package app.syncboard.ipc

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.pm.ServiceInfo
import android.os.Build
import android.os.IBinder
import android.util.Log

/**
 * Keeps the LSPosed clipboard pipe alive while the app is in the background, and (next
 * step) hosts the sync engine in-process instead of the adb shell daemon.
 */
class LsposedSyncService : Service() {
    override fun onBind(intent: Intent?): IBinder? = null

    override fun onCreate() {
        super.onCreate()
        val nm = getSystemService(NotificationManager::class.java)
        nm.createNotificationChannel(NotificationChannel(CH, "剪贴板桥接", NotificationManager.IMPORTANCE_MIN))
        val n = Notification.Builder(this, CH)
            .setSmallIcon(app.syncboard.R.drawable.ic_tile)
            .setContentTitle("YuClipboard 剪贴板桥接")
            .setContentText("LSPosed 模块已连接")
            .setOngoing(true)
            .build()
        if (Build.VERSION.SDK_INT >= 29) startForeground(9, n, ServiceInfo.FOREGROUND_SERVICE_TYPE_DATA_SYNC)
        else startForeground(9, n)
        ClipPipe.start()
        ClipPipe.onClip { text ->
            Log.i("YuClip", "engine sees: " + text.take(40))
        }
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int = START_STICKY

    companion object {
        private const val CH = "bridge"
        fun start(ctx: Context) {
            runCatching { ctx.startForegroundService(Intent(ctx, LsposedSyncService::class.java)) }
                .onFailure { Log.w("YuClip", "bridge service not started", it) }
        }
    }
}
