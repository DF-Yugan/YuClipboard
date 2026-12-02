package app.syncboard.ipc

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.pm.ServiceInfo
import android.os.Build
import android.os.Environment
import android.os.IBinder
import android.os.Process
import android.util.Log
import app.syncboard.daemon.Clip
import app.syncboard.daemon.ClipboardBridge
import app.syncboard.daemon.Config
import app.syncboard.daemon.Engine
import app.syncboard.daemon.IpcServer
import java.io.File
import java.text.SimpleDateFormat
import java.util.Date

/**
 * In-app replacement for the adb shell daemon: hosts the sync engine in the app process,
 * fed by the LSPosed module inside SystemUI (see [ClipPipe]). The IPC server is the same
 * one the daemon uses, so the existing UI works unchanged.
 */
class LsposedSyncService : Service() {
    private fun log(msg: String) {
        android.util.Log.i("YuClip", msg)
        runCatching {
            val f = File(filesDir, "bridge.log")
            f.appendText(SimpleDateFormat("HH:mm:ss.SSS").format(Date()) + " " + msg + "\n")
        }
    }

    @Volatile private var bridge: ClipboardBridge? = null

    private val clipReceiver = object : android.content.BroadcastReceiver() {
        override fun onReceive(c: Context?, i: Intent?) {
            val text = i?.getStringExtra("text") ?: return
            if (text.isEmpty()) return
            log("clip via broadcast, ${text.length} chars")
            runCatching { bridge?.inject(Clip.Text(text)) }
                .onFailure { log("inject failed: ${it.javaClass.simpleName}: ${it.message}") }
        }
    }

    override fun onBind(intent: Intent?): IBinder? = null

    override fun onCreate() {
        super.onCreate()
        val nm = getSystemService(NotificationManager::class.java)
        nm.createNotificationChannel(NotificationChannel(CH, "同步服务", NotificationManager.IMPORTANCE_MIN))
        val n = Notification.Builder(this, CH)
            .setSmallIcon(app.syncboard.R.drawable.ic_tile)
            .setContentTitle("YuClipboard 同步服务")
            .setContentText("LSPosed 剪贴板桥接已启用")
            .setOngoing(true)
            .build()
        if (Build.VERSION.SDK_INT >= 29) startForeground(9, n, ServiceInfo.FOREGROUND_SERVICE_TYPE_DATA_SYNC)
        else startForeground(9, n)

        log("service onCreate")
        ClipPipe.appContext = applicationContext
        ClipPipe.start()
        log("ClipPipe started")
        try {
            val b = ClipboardBridge(applicationContext, external = true)
            bridge = b
            val filter = android.content.IntentFilter(ACTION_CLIP)
            if (Build.VERSION.SDK_INT >= 33) registerReceiver(clipReceiver, filter, Context.RECEIVER_EXPORTED)
            else registerReceiver(clipReceiver, filter)
            val cfg = Config.load(File(filesDir, "engine.json"))
            val dl = File(Environment.getExternalStoragePublicDirectory(Environment.DIRECTORY_DOWNLOADS), "SyncBoard").apply { mkdirs() }
            var server: IpcServer? = null
            val e = Engine(cfg, b, dl) { ev -> runCatching { server?.broadcast(ev) } }
            server = IpcServer.bind { Process.myUid() }
            server.start(e, b)
            ClipPipe.onClip { t -> b.inject(Clip.Text(t)) }
            engineRef = e
            e.start()
            log("engine started in-app, port 53317")
        } catch (t: Throwable) {
            log("engine failed: " + android.util.Log.getStackTraceString(t))
        }
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        if (intent?.action == ACTION_PAIR) {
            val host = intent.getStringExtra("host")
            val port = intent.getIntExtra("port", 53317)
            log("pair requested host=$host port=$port")
            val e = engineRef
            if (host != null && e != null) {
                runCatching { e.pairCode(host, port) }
                    .onFailure { log("pair failed: ${it.javaClass.simpleName}: ${it.message}") }
            } else log("pair skipped: engine=$e host=$host")
        }
        return START_STICKY
    }

    companion object {
        private const val CH = "bridge"
        const val ACTION_PAIR = "app.syncboard.action.PAIR"
        const val ACTION_CLIP = "app.syncboard.CLIP"
        @Volatile private var engineRef: Engine? = null
        @Volatile private var started = false
        fun start(ctx: Context) {
            if (started) return
            started = true
            runCatching { ctx.startForegroundService(Intent(ctx, LsposedSyncService::class.java)) }
                .onFailure { Log.w("YuClip", "service not started", it); started = false }
        }
    }
}
