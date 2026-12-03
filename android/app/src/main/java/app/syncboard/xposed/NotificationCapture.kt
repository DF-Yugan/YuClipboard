package app.syncboard.xposed

import android.app.Notification
import android.content.Context
import android.content.Intent
import android.os.Binder
import de.robv.android.xposed.XC_MethodHook
import de.robv.android.xposed.XposedBridge
import de.robv.android.xposed.XposedHelpers

/**
 * Captures notifications at NotificationManagerService, the single system_server enqueue
 * point. This does not depend on the app's NotificationListenerService or app process.
 */
object NotificationCapture {
    const val ACTION = "app.syncboard.NOTIFICATION_CAPTURE"
    const val EXTRA_PACKAGE = "pkg"
    const val EXTRA_TITLE = "title"
    const val EXTRA_TEXT = "text"
    const val EXTRA_TIME = "ts"
    const val EXTRA_SOURCE = "source"
    const val EXTRA_INTERNAL = "yuclip.internal"

    private const val NMS = "com.android.server.notification.NotificationManagerService"
    private const val LISTENER_WRAPPER =
        "android.service.notification.NotificationListenerService\$NotificationListenerWrapper"
    private const val SYSTEM_UI = "com.android.systemui"
    private const val APP = "app.syncboard"
    private const val DEDUP_MS = 8_000L
    private val recent = LinkedHashMap<String, Long>(128, 0.75f, true)

    @Volatile private var installed = false
    @Volatile private var systemUiInstalled = false

    @Synchronized
    fun install(classLoader: ClassLoader) {
        if (installed) return
        runCatching {
            val nms = XposedHelpers.findClass(NMS, classLoader)
            XposedBridge.hookAllMethods(nms, "enqueueNotificationInternal", object : XC_MethodHook() {
                override fun afterHookedMethod(param: MethodHookParam) {
                    if (param.args == null) return
                    val method = param.method as? java.lang.reflect.Method ?: return
                    val idx = method.parameterTypes.indexOfFirst { it == Notification::class.java }
                    if (idx < 0 || idx >= param.args.size) return
                    val n = param.args[idx] as? Notification ?: return
                    val pkg = param.args.firstOrNull { it is String } as? String ?: return
                    capture(param.thisObject, pkg, n, "system_server")
                }
            })
            installed = true
            SystemUiEngine.log("system notification hook installed")
        }.onFailure {
            SystemUiEngine.log("system notification hook failed: ${it.javaClass.simpleName}: ${it.message}")
        }
    }

    /** Hooks the NotificationListenerService Binder callback inside SystemUI. */
    @Synchronized
    fun installSystemUi(classLoader: ClassLoader) {
        if (systemUiInstalled) return
        runCatching {
            val wrapper = XposedHelpers.findClass(LISTENER_WRAPPER, classLoader)
            XposedBridge.hookAllMethods(wrapper, "onNotificationPosted", object : XC_MethodHook() {
                override fun afterHookedMethod(param: MethodHookParam) {
                    val sbn = param.args.firstOrNull { it is android.service.notification.StatusBarNotification }
                        as? android.service.notification.StatusBarNotification ?: return
                    val ctx = SystemUiEngine.appContext ?: return
                    capture(ctx, sbn.packageName, sbn.notification ?: return, "systemui")
                }
            })
            systemUiInstalled = true
            SystemUiEngine.log("SystemUI notification listener hook installed")
        }.onFailure {
            SystemUiEngine.log("SystemUI notification hook failed: ${it.javaClass.simpleName}: ${it.message}")
        }
    }

    private fun capture(nmsOrContext: Any, pkg: String, n: Notification, source: String) {
        if (pkg == SYSTEM_UI || pkg == "android") return
        if (n.flags and (Notification.FLAG_ONGOING_EVENT or Notification.FLAG_FOREGROUND_SERVICE or Notification.FLAG_GROUP_SUMMARY) != 0) return
        val extras = n.extras ?: return
        if (pkg == APP && extras.getBoolean(EXTRA_INTERNAL, false)) return
        val title = extras.getCharSequence(Notification.EXTRA_TITLE)?.toString().orEmpty()
        val text = buildText(n, extras)
        if (title.isBlank() && text.isBlank()) return
        val key = "$pkg\u0001$title\u0001$text"
        synchronized(this) {
            val now = System.currentTimeMillis()
            if (recent.size > 256) {
                val it = recent.entries.iterator()
                while (it.hasNext()) if (now - it.next().value >= DEDUP_MS) it.remove()
            }
            val last = recent[key]
            if (last != null && now - last < DEDUP_MS) return
            recent[key] = now
        }
        val ctx = nmsOrContext as? Context
            ?: runCatching { XposedHelpers.getObjectField(nmsOrContext, "mContext") as Context }.getOrNull()
            ?: systemContext()
            ?: return
        val i = Intent(ACTION).setPackage(SYSTEM_UI)
            .putExtra(EXTRA_PACKAGE, pkg)
            .putExtra(EXTRA_TITLE, title.take(200))
            .putExtra(EXTRA_TEXT, text.take(2000))
            .putExtra(EXTRA_TIME, System.currentTimeMillis())
            .putExtra(EXTRA_SOURCE, source)
        sendAsSystem(ctx, i)
    }

    private fun buildText(n: Notification, extras: android.os.Bundle): String {
        val out = StringBuilder(160)
        extras.getCharSequence(Notification.EXTRA_TEXT)?.let { out.append(it).append(' ') }
        extras.getCharSequence(Notification.EXTRA_BIG_TEXT)?.let { out.append(it).append(' ') }
        extras.getCharSequence(Notification.EXTRA_SUB_TEXT)?.let { out.append(it).append(' ') }
        extras.getParcelableArray(Notification.EXTRA_MESSAGES)?.forEach { item ->
            val b = item as? android.os.Bundle ?: return@forEach
            b.getCharSequence("text")?.let { out.append(it).append(' ') }
        }
        n.tickerText?.let { out.append(it).append(' ') }
        return out.toString().trim()
    }

    private fun sendAsSystem(ctx: Context, intent: Intent) {
        val identity = Binder.clearCallingIdentity()
        try {
            runCatching {
                val uh = Class.forName("android.os.UserHandle")
                val system = uh.getField("SYSTEM").get(null)
                Context::class.java
                    .getMethod("sendBroadcastAsUser", Intent::class.java, uh)
                    .invoke(ctx, intent, system)
            }.onFailure {
                ctx.sendBroadcast(intent)
            }
        } finally {
            Binder.restoreCallingIdentity(identity)
        }
    }

    private fun systemContext(): Context? = runCatching {
        val at = Class.forName("android.app.ActivityThread")
        val current = at.getDeclaredMethod("currentActivityThread").invoke(null) ?: return null
        at.getDeclaredMethod("getSystemContext").apply { isAccessible = true }.invoke(current) as Context
    }.getOrNull()
}
