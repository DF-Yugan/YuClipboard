package app.syncboard.xposed

import android.content.ClipboardManager
import android.content.Context
import android.os.Handler
import android.os.Looper
import android.util.Log
import de.robv.android.xposed.IXposedHookLoadPackage
import de.robv.android.xposed.XC_MethodHook
import de.robv.android.xposed.XposedBridge
import de.robv.android.xposed.callbacks.XC_LoadPackage.LoadPackageParam
import org.json.JSONObject
import android.net.LocalSocket
import android.net.LocalSocketAddress

/**
 * Runs inside com.android.systemui (uid 1000), where reading the clipboard is allowed
 * from the background on every Android version. Every clip we see is forwarded to the
 * YuClipboard app over an abstract-namespace LocalSocket; the app owns the sync engine
 * and does the writing (background writes are unrestricted).
 */
class Module : IXposedHookLoadPackage {

    override fun handleLoadPackage(lpparam: LoadPackageParam) {
        if (lpparam.packageName != "com.android.systemui") return
        XposedBridge.log("[YuClip] loaded into " + lpparam.packageName)
        try {
            hookApplication()
        } catch (t: Throwable) {
            XposedBridge.log("[YuClip] hook failed: $t")
        }
    }

    private fun hookApplication() {
        XposedBridge.hookAllMethods(android.app.Application::class.java, "onCreate", object : XC_MethodHook() {
            override fun afterHookedMethod(param: MethodHookParam) {
                val app = param.thisObject as? Context ?: return
                try {
                    attach(app)
                } catch (t: Throwable) {
                    XposedBridge.log("[YuClip] attach failed: $t")
                }
            }
        })
    }

    private fun attach(ctx: Context) {
        val cm = ctx.getSystemService(Context.CLIPBOARD_SERVICE) as? ClipboardManager ?: return
        val main = Handler(Looper.getMainLooper())
        main.post {
            cm.addPrimaryClipChangedListener {
                runCatching { forward(cm) }
            }
        }
        XposedBridge.log("[YuClip] clipboard listener registered")
        try {
            SystemUiEngine.start(ctx)
        } catch (t: Throwable) {
            XposedBridge.log("[YuClip] SystemUiEngine failed: $t")
        }
    }

    private fun forward(cm: ClipboardManager) {
        val clip = cm.primaryClip ?: return
        val desc = clip.description ?: return
        if (desc.extras?.getBoolean("android.content.extra.IS_SENSITIVE") == true) return
        if (desc.label?.toString() == "SyncBoard" || desc.label?.toString() == "YuClipboard") return
        if (clip.itemCount == 0) return
        val text = clip.getItemAt(0).text?.toString() ?: return
        if (text.isEmpty()) return
        val msg = JSONObject().put("t", "clip").put("text", text).put("ts", System.currentTimeMillis())
        Sender.send(msg.toString())
    }

    /** One long-lived abstract-namespace socket, reconnected whenever the app restarts. */
    private object Sender {
        private const val ACTION_CLIP = "app.syncboard.CLIP"
        @Volatile private var socketBroken = false
        @Volatile private var lastBroadcast: String? = null
        private val NAME = "app.syncboard.clip"
        @Volatile private var sock: LocalSocket? = null
        @Volatile private var last: String? = null
        private val lock = Any()

        fun send(line: String) {
            last = line
            synchronized(lock) {
                if (socketBroken) { fallback(line); return }
                var s = sock
                if (s == null || !s.isConnected) {
                    s = try {
                        LocalSocket().apply {
                            connect(LocalSocketAddress(NAME, LocalSocketAddress.Namespace.ABSTRACT))
                        }.also { sock = it }
                    } catch (e: Exception) {
                        SystemUiEngine.log("socket connect failed: ${e.javaClass.simpleName}: ${e.message}")
                        socketBroken = true
                        fallback(line)
                        return
                    }
                }
                try {
                    s.outputStream.write((line + "\n").toByteArray())
                    s.outputStream.flush()
                } catch (e: Exception) {
                    SystemUiEngine.log("socket write failed: ${e.javaClass.simpleName}: ${e.message}")
                    runCatching { s.close() }
                    sock = null
                    fallback(line)
                }
            }
        }

        /** If the abstract socket is blocked (SELinux / app restart), use an explicit broadcast. */
        private fun fallback(line: String) {
            runCatching {
                val app = SystemUiEngine.appContext ?: return
                val text = JSONObject(line).optString("text")
                if (text.isEmpty()) return
                if (text == lastBroadcast) return
                lastBroadcast = text
                val i = android.content.Intent(ACTION_CLIP).setPackage("app.syncboard")
                i.putExtra("text", text)
                app.sendBroadcast(i)
                SystemUiEngine.log("fallback broadcast sent, ${text.length} chars")
            }.onFailure { SystemUiEngine.log("fallback failed: ${it.javaClass.simpleName}: ${it.message}") }
        }

        private fun schedule() {
            Thread {
                Thread.sleep(2000)
                last?.let { send(it) }
            }.apply { isDaemon = true }.start()
        }
    }
}
