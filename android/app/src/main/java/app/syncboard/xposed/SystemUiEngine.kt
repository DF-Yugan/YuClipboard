package app.syncboard.xposed

import android.content.ClipboardManager
import android.content.Context
import android.util.Log
import java.io.File
import java.text.SimpleDateFormat
import java.util.Date
import java.util.Locale

/**
 * 跑在 com.android.systemui 进程里的最小引擎。
 *
 * 当前阶段（P0）只做三件事：
 *  1. 证明模块代码确实被注入并执行（写日志到 SystemUI 私有目录）；
 *  2. 常驻监听剪贴板变化，把文本写入日志（P1 再接到局域网连接上）；
 *  3. 起一个 LocalSocket，供 App 进程查询引擎状态（后续 P2 用）。
 *
 * 约束：所有异常必须吞掉，绝不抛到 SystemUI 主线程。
 */
object SystemUiEngine {
    private const val TAG = "YuClipSysUI"
    private const val SOCKET_NAME = "app.syncboard.sysui"

    @Volatile var appContext: Context? = null
    @Volatile private var started = false
    @Volatile private var logFile: File? = null
    @Volatile private var lastClip: String = ""

    fun start(context: Context) {
        appContext = context.applicationContext
        if (started) return
        started = true
        try {
            logFile = pickLogFile(context)
            log("engine start, pid=${android.os.Process.myPid()}, uid=${android.os.Process.myUid()}")
            hookClipboard(context)
            startStatusSocket()
        } catch (t: Throwable) {
            log("engine start failed: ${t.javaClass.simpleName}: ${t.message}")
        }
    }

    /** 依次尝试若干可写位置；SystemUI 进程 uid 为 system，私有目录通常可写。 */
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
                // 继续尝试下一个
            }
        }
        return null
    }

    private fun hookClipboard(context: Context) {
        val cm = context.getSystemService(Context.CLIPBOARD_SERVICE) as ClipboardManager
        cm.addPrimaryClipChangedListener {
            try {
                val clip = cm.primaryClip
                val text = clip?.takeIf { it.itemCount > 0 }?.getItemAt(0)?.coerceToText(context)?.toString()
                if (text.isNullOrEmpty()) return@addPrimaryClipChangedListener
                if (text == lastClip) return@addPrimaryClipChangedListener
                lastClip = text
                log("clip: ${text.take(120)}")
            } catch (t: Throwable) {
                log("clip error: ${t.javaClass.simpleName}: ${t.message}")
            }
        }
    }

    /** App 打开时连这里，拿引擎状态。P0 只回一行 JSON。 */
    private fun startStatusSocket() {
        Thread {
            try {
                val server = android.net.LocalServerSocket(SOCKET_NAME)
                while (!Thread.currentThread().isInterrupted) {
                    val socket = try {
                        server.accept()
                    } catch (t: Throwable) {
                        log("socket accept failed: ${t.message}")
                        break
                    }
                    try {
                        socket.getOutputStream().bufferedWriter().use { w ->
                            w.write("{\"ok\":true,\"last\":\"${escape(lastClip.take(80))}\"}")
                            w.write("\n")
                            w.flush()
                        }
                    } catch (_: Throwable) {
                    } finally {
                        try { socket.close() } catch (_: Throwable) {}
                    }
                }
            } catch (t: Throwable) {
                log("socket server failed: ${t.javaClass.simpleName}: ${t.message}")
            }
        }.also { it.isDaemon = true }.start()
    }

    private fun escape(s: String) = s.replace("\\", "\\\\").replace("\"", "\\\"")

    fun log(msg: String) {
        val line = "${SimpleDateFormat("MM-dd HH:mm:ss.SSS", Locale.US).format(Date())} $msg"
        Log.i(TAG, line)
        try {
            logFile?.appendText("$line\n")
        } catch (_: Throwable) {
        }
    }
}
