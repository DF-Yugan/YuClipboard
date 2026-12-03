package app.syncboard.xposed

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.os.Build
import android.os.Environment
import android.util.Log
import app.syncboard.daemon.ClipboardBridge
import app.syncboard.daemon.Cloud
import app.syncboard.daemon.Config
import app.syncboard.daemon.DaemonLog
import app.syncboard.daemon.Engine
import app.syncboard.daemon.ImageStore
import app.syncboard.daemon.IpcServer
import org.json.JSONObject
import java.io.File
import java.text.SimpleDateFormat
import java.util.Date
import java.util.Locale

/**
 * Hosts the real sync engine in SystemUI. The app is only an IPC client: once it has been
 * configured it can be closed or killed without stopping clipboard/cloud/SMS/notification work.
 */
object SystemUiEngine {
    private const val TAG = "YuClipSysUI"
    private const val APP = "app.syncboard"
    private const val CLOUD_CHANNEL = "ysync-cloud"
    private const val FILES_CHANNEL = "ysync-files"

    @Volatile var appContext: Context? = null
        private set
    @Volatile private var started = false
    @Volatile private var logFile: File? = null
    @Volatile private var engine: Engine? = null
    @Volatile private var ipc: IpcServer? = null

    @Synchronized
    fun start(context: Context) {
        appContext = context.applicationContext
        if (started) return
        started = true
        logFile = pickLogFile(context)
        log("engine start, pid=${android.os.Process.myPid()}, uid=${android.os.Process.myUid()}")
        removeLegacyNotificationChannels(context)
        registerCaptureReceiver(context)
        Thread({
            try {
                startEngine(context)
            } catch (t: Throwable) {
                started = false
                log("engine failed: ${t.javaClass.simpleName}: ${t.message}")
            }
        }, "yuclip-engine-host").apply { isDaemon = true }.start()
    }

    private fun startEngine(context: Context) {
        DaemonLog.configure(File(context.filesDir, "daemon.log"))
        Cloud.configureOutbox(File(context.filesDir, "notif-outbox"))
        val config = Config.load(File(context.filesDir, "engine.json"))
        val bridge = ClipboardBridge(context)
        runCatching {
            bridge.migrateGalleryAlbum(ClipboardBridge.LEGACY_ALBUM_PATH, ClipboardBridge.ALBUM_PATH)
        }
        bridge.removeLegacyClipboardAlbum()
        runCatching { bridge.dedupeGallery(ClipboardBridge.ALBUM_PATH) }
        runCatching { bridge.cleanupGallery(ClipboardBridge.ALBUM_PATH, config.settings.imageRetainDays) }
        val privateDownloadDir = File(
            context.getExternalFilesDir(Environment.DIRECTORY_DOWNLOADS) ?: context.filesDir,
            "SyncBoard",
        )
        val downloadDir = receiveDirectory(privateDownloadDir)

        var server: IpcServer? = null
        val appUid = runCatching {
            context.packageManager.getApplicationInfo(APP, 0).uid
        }.getOrDefault(-1)
        val e = Engine(
            config,
            bridge,
            downloadDir,
            { event -> runCatching { server?.broadcast(event) } },
            ImageStore(File(context.filesDir, "clip-images")) { config.settings },
            notify = { title, text -> postPhoneNotification(context, title, text) },
            appContext = context,
            systemSide = true,
        )
        server = IpcServer.bind({ appUid }, { IpcServer.LOCAL_TOKEN })
        server.start(e, bridge)
        ipc = server
        engine = e
        e.start()
        log("sync engine started in SystemUI, appUid=$appUid, port=${IpcServer.PORT}")
    }

    private fun registerCaptureReceiver(context: Context) {
        val receiver = object : BroadcastReceiver() {
            override fun onReceive(c: Context, i: Intent) {
                when (i.action) {
                    NotificationCapture.ACTION -> {
                        val pkg = i.getStringExtra(NotificationCapture.EXTRA_PACKAGE).orEmpty()
                        val title = i.getStringExtra(NotificationCapture.EXTRA_TITLE).orEmpty()
                        val text = i.getStringExtra(NotificationCapture.EXTRA_TEXT).orEmpty()
                        if (pkg.isBlank() || title.isBlank() && text.isBlank()) return
                        log("notification captured via ${i.getStringExtra(NotificationCapture.EXTRA_SOURCE) ?: "unknown"}: $pkg")
                        engine?.onNotification(
                            JSONObject()
                                .put("pkg", pkg)
                                .put("title", title.take(200))
                                .put("text", text.take(2000))
                                .put("ts", i.getLongExtra(NotificationCapture.EXTRA_TIME, System.currentTimeMillis())),
                        )
                    }
                    SmsCapture.ACTION -> {
                        val body = i.getStringExtra(SmsCapture.EXTRA_BODY).orEmpty()
                        if (body.isBlank()) return
                        engine?.onSms(
                            i.getStringExtra(SmsCapture.EXTRA_ADDRESS).orEmpty(),
                            body.take(4000),
                            i.getLongExtra(SmsCapture.EXTRA_TIME, System.currentTimeMillis()),
                        )
                    }
                }
            }
        }
        val filter = IntentFilter(NotificationCapture.ACTION).apply { addAction(SmsCapture.ACTION) }
        if (Build.VERSION.SDK_INT >= 33) {
            context.registerReceiver(receiver, filter, Context.RECEIVER_EXPORTED)
        } else {
            @Suppress("UnspecifiedRegisterReceiverFlag")
            context.registerReceiver(receiver, filter)
        }
    }

    private fun postPhoneNotification(context: Context, title: String, text: String) {
        runCatching {
            val nm = context.getSystemService(NotificationManager::class.java)
            val file = title == "文件已接收" || title == "截图已同步"
            val channel = if (file) FILES_CHANNEL else CLOUD_CHANNEL
            nm.createNotificationChannel(
                NotificationChannel(
                    channel,
                    if (file) "YSync 文件" else "YSync 云端",
                    NotificationManager.IMPORTANCE_HIGH,
                ),
            )
            val n = Notification.Builder(context, channel)
                .setSmallIcon(android.R.drawable.stat_notify_chat)
                .setContentTitle(title.take(60))
                .setContentText(text.take(300))
                .setStyle(Notification.BigTextStyle().bigText(text.take(400)))
                .setAutoCancel(true)
                .addExtras(android.os.Bundle().apply {
                    putBoolean(NotificationCapture.EXTRA_INTERNAL, true)
                })
                .build()
            nm.notify(title.hashCode(), n)
        }.onFailure { log("phone notification failed: ${it.javaClass.simpleName}: ${it.message}") }
    }

    private fun removeLegacyNotificationChannels(context: Context) {
        runCatching {
            val nm = context.getSystemService(NotificationManager::class.java)
            val legacy = setOf("yuclipboard-cloud", "syncboard-files")
            nm.activeNotifications
                .filter { it.notification.channelId in legacy }
                .forEach { nm.cancel(it.tag, it.id) }
            nm.deleteNotificationChannel("yuclipboard-cloud")
            nm.deleteNotificationChannel("syncboard-files")
        }.onFailure { log("legacy notification channel cleanup failed: ${it.message}") }
    }

    /**
     * Public Downloads is visible in phone file managers. SystemUI is a
     * privileged process, so it can write there directly; keep its private
     * external directory only as a compatibility fallback.
     */
    private fun receiveDirectory(oldDir: File): File {
        val public = File(
            Environment.getExternalStoragePublicDirectory(Environment.DIRECTORY_DOWNLOADS),
            "SyncBoard",
        )
        val target = if (public.isDirectory || public.mkdirs()) public else oldDir
        target.mkdirs()
        if (target != oldDir) migrateDownloads(oldDir, target)
        log("file receive directory: ${target.absolutePath}")
        return target
    }

    /** Move files produced by older builds out of SystemUI's hidden app storage. */
    private fun migrateDownloads(oldDir: File, target: File) {
        val files = oldDir.listFiles()?.filter { it.isFile } ?: return
        for (source in files) {
            val dest = File(target, source.name)
            if (dest.exists()) continue
            val moved = runCatching {
                if (!source.renameTo(dest)) source.copyTo(dest, overwrite = false)
                source.delete()
                true
            }.getOrDefault(false)
            if (moved) log("migrated received file: ${source.name}")
        }
    }

    /** Try SystemUI-private storage first; a diagnostic mirror is only a last resort. */
    private fun pickLogFile(context: Context): File? {
        val candidates = listOf(
            File(context.filesDir, "yuclipboard.log"),
            File(context.getExternalFilesDir(null) ?: File("/sdcard"), "yuclipboard.log"),
            File("/data/local/tmp/yuclipboard_sysui.log"),
        )
        for (f in candidates) {
            try {
                f.parentFile?.mkdirs()
                f.appendText("")
                return f
            } catch (_: Throwable) {
            }
        }
        return null
    }

    fun log(msg: String) {
        val line = "${SimpleDateFormat("MM-dd HH:mm:ss.SSS", Locale.US).format(Date())} $msg"
        Log.i(TAG, line)
        try {
            logFile?.appendText("$line\n")
        } catch (_: Throwable) {
        }
    }
}
