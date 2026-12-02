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
import app.syncboard.daemon.DeviceClient
import app.syncboard.daemon.Engine
import app.syncboard.daemon.ImageStore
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

    // ---- screenshots: MIUI drops a new file under Pictures/Screenshots; forward it ----
    private val ui = android.os.Handler(android.os.Looper.getMainLooper())
    @Volatile private var lastShotId = -1L
    private val shotObserver = object : android.database.ContentObserver(ui) {
        override fun onChange(selfChange: Boolean, uri: android.net.Uri?) { scheduleShotScan() }
    }

    private fun scheduleShotScan() {
        ui.removeCallbacks(shotScan)
        ui.postDelayed(shotScan, 1200)
    }

    private val shotScan = Runnable {
        Thread {
            runCatching { scanScreenshots() }
                .onFailure { log("screenshot scan failed: ${it.javaClass.simpleName}: ${it.message}") }
        }.start()
    }

    private fun scanScreenshots() {
        val projection = arrayOf(
            android.provider.BaseColumns._ID,
            android.provider.MediaStore.MediaColumns.RELATIVE_PATH,
            android.provider.MediaStore.MediaColumns.DATE_ADDED,
            android.provider.MediaStore.MediaColumns.MIME_TYPE,
        )
        val since = System.currentTimeMillis() / 1000 - 20
        val cursor = contentResolver.query(
            android.provider.MediaStore.Images.Media.EXTERNAL_CONTENT_URI, projection,
            "${android.provider.MediaStore.MediaColumns.DATE_ADDED} >= ?", arrayOf(since.toString()),
            "${android.provider.MediaStore.MediaColumns.DATE_ADDED} DESC",
        ) ?: return
        cursor.use { c ->
            while (c.moveToNext()) {
                val id = c.getLong(0)
                val path = c.getString(1) ?: ""
                val mime = c.getString(3) ?: ""
                if (id <= lastShotId) continue
                lastShotId = id
                if (!path.contains("Screenshot", true) || path.contains("YuClipboard")) continue
                if (!mime.startsWith("image/")) continue
                val uri = android.content.ContentUris.withAppendedId(
                    android.provider.MediaStore.Images.Media.EXTERNAL_CONTENT_URI, id)
                val bytes = contentResolver.openInputStream(uri)?.use { it.readBytes() } ?: continue
                log("screenshot captured, ${bytes.size} bytes (id=$id, $path)")
                bridge?.inject(Clip.Image(bytes))
            }
        }
    }

    private val imageReceiver = object : android.content.BroadcastReceiver() {
        override fun onReceive(c: Context?, i: Intent?) {
            val uri = i?.getStringExtra("uri")?.let { android.net.Uri.parse(it) } ?: return
            Thread {
                runCatching {
                    val bytes = contentResolver.openInputStream(uri)?.use { it.readBytes() } ?: return@Thread
                    log("image via broadcast, ${bytes.size} bytes")
                    bridge?.inject(Clip.Image(bytes))
                }.onFailure { log("image inject failed: ${it.javaClass.simpleName}: ${it.message}") }
            }.start()
        }
    }

    override fun onBind(intent: Intent?): IBinder? = null

    /** A notification for mail/relay pushes; posted from the app so MIUI does not drop it. */
    private fun postCloud(title: String, text: String) {
        runCatching {
            val nm = getSystemService(NotificationManager::class.java)
            nm.createNotificationChannel(NotificationChannel(CLOUD_CH, "云端通知", NotificationManager.IMPORTANCE_HIGH))
            val n = Notification.Builder(this, CLOUD_CH)
                .setSmallIcon(app.syncboard.R.drawable.ic_tile)
                .setContentTitle(title.take(60))
                .setContentText(text.take(400))
                .setStyle(Notification.BigTextStyle().bigText(text.take(400)))
                .setAutoCancel(true)
                .build()
            nm.notify(title.hashCode(), n)
        }.onFailure { log("cloud notification failed: ${it.javaClass.simpleName}: ${it.message}") }
    }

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
            val imgFilter = android.content.IntentFilter(ACTION_CLIP_IMAGE)
            if (Build.VERSION.SDK_INT >= 33) registerReceiver(imageReceiver, imgFilter, Context.RECEIVER_EXPORTED)
            else registerReceiver(imageReceiver, imgFilter)
            contentResolver.registerContentObserver(
                android.provider.MediaStore.Images.Media.EXTERNAL_CONTENT_URI, true, shotObserver)
            log("screenshot observer registered")
            val cfg = Config.load(File(filesDir, "engine.json"))
            val dl = File(Environment.getExternalStoragePublicDirectory(Environment.DIRECTORY_DOWNLOADS), "SyncBoard").apply { mkdirs() }
            var server: IpcServer? = null
            val e = Engine(cfg, b, dl, { ev -> runCatching { server?.broadcast(ev) } },
                ImageStore(File(filesDir, "clip")) { cfg.settings },
                notify = { t, x -> postCloud(t, x) },
                setClip = { text ->
                    DeviceClient.send(this, org.json.JSONObject().put("op", "clip").put("text", text))
                })
            val token = java.util.UUID.randomUUID().toString()
            localToken = token
            val bound = runCatching { IpcServer.bind({ Process.myUid() }) { token } }.getOrNull()
            if (bound == null) {
                log("IPC port busy - the daemon owns sync, in-app engine stays off")
                return
            }
            server = bound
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
        private const val CLOUD_CH = "cloud"
        const val ACTION_CLOUD_NOTIFY = "app.syncboard.CLOUD_NOTIFY"
        const val ACTION_PAIR = "app.syncboard.action.PAIR"
        const val ACTION_CLIP = "app.syncboard.CLIP"
        const val ACTION_CLIP_IMAGE = "app.syncboard.CLIP_IMAGE"
        @Volatile private var engineRef: Engine? = null
        /** Shared secret for in-process IPC; Android hides /proc/net/tcp from apps. */
        @Volatile var localToken: String? = null
        @Volatile private var started = false
        fun start(ctx: Context) {
            if (started) return
            started = true
            runCatching { ctx.startForegroundService(Intent(ctx, LsposedSyncService::class.java)) }
                .onFailure { Log.w("YuClip", "service not started", it); started = false }
        }
    }
}
