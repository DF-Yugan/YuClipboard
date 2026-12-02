package app.syncboard.xposed

import android.content.ClipboardManager
import android.content.Intent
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
    private const val ACTION_CLIP_SYNC = "app.syncboard.CLIP_SYNC"
    private const val CLIP_FILE = "clip.txt"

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
            log("hookClipboard done")
            startClipPoll(context)
            log("startClipPoll called")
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
                val text = clipboardText(context, cm.primaryClip)
                    ?: return@addPrimaryClipChangedListener
                if (text == lastClip) return@addPrimaryClipChangedListener
                lastClip = text
                log("clip: ${text.take(120)}")
                pushClip(context, text)
            } catch (t: Throwable) {
                log("clip error: ${t.javaClass.simpleName}: ${t.message}")
            }
        }
    }

    /** 只认纯文本：图片和文件走 ACTION_CLIP_IMAGE，二进制内容不能当文字转发。 */
    private fun clipboardText(ctx: Context, clip: android.content.ClipData?): String? {
        if (clip == null || clip.itemCount == 0) return null
        val item = clip.getItemAt(0)
        if (item.uri != null) return null
        val text = item.text?.toString() ?: item.htmlText ?: return null
        if (text.isEmpty() || text.length > 20000) return null
        for (ch in text) {
            if (ch.code < 32 && ch != '\n' && ch != '\r' && ch != '\t') return null
        }
        return text
    }

    /** 有的 ROM 不回调监听器，兜底每 1.5 秒轮询一次。 */
    private fun startClipPoll(context: Context) {
        Thread {
            log("clip poll thread started")
            while (true) {
                try {
                    Thread.sleep(1500)
                    val ctx = appContext ?: continue
                    val cm = ctx.getSystemService(Context.CLIPBOARD_SERVICE) as ClipboardManager
                    val text = clipboardText(ctx, cm.primaryClip)
                    if (text == null || text == lastClip) continue
                    lastClip = text
                    log("clip poll: ${text.take(80)}")
                    pushClip(ctx, text)
                } catch (_: Throwable) {
                }
            }
        }.also { it.isDaemon = true }.start()
    }

    /** 把新剪贴板内容推给 SyncBoard（后台读剪贴板只有 system 进程做得到）。 */
    private fun pushClip(context: Context, text: String) {
        runCatching {
            java.io.File(context.filesDir, CLIP_FILE).writeText(text)
        }.onFailure { log("clip file write failed: ${it.message}") }
        try {
            context.sendBroadcast(
                Intent(ACTION_CLIP_SYNC).putExtra("text", text),
            )
            log("clip sync sent: ${text.length} chars")
        } catch (t: Throwable) {
            log("clip sync failed: ${t.javaClass.simpleName}: ${t.message}")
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
