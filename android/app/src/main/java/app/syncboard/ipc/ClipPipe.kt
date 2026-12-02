package app.syncboard.ipc

import android.util.Log
import org.json.JSONObject
import java.io.BufferedReader
import java.io.InputStreamReader
import android.net.LocalServerSocket
import android.net.LocalSocket
import java.util.concurrent.CopyOnWriteArrayList

/**
 * Receives clipboard events from the LSPosed module running inside com.android.systemui.
 * The module can read the clipboard from the background; this end just parses and hands
 * the text to whoever listens (the sync service, later the engine).
 */
object ClipPipe {
    private const val TAG = "YuClip"
    private const val NAME = "app.syncboard.clip"
    @Volatile private var server: LocalServerSocket? = null
    @Volatile var lastText: String? = null
        private set
    @Volatile var lastTs: Long = 0L
        private set
    /** Text the engine wrote itself; the module never sends it, but guard anyway. */
    @Volatile var echo: String? = null
    private val listeners = CopyOnWriteArrayList<(String) -> Unit>()

    fun onClip(l: (String) -> Unit) { listeners.add(l) }
    fun offClip(l: (String) -> Unit) { listeners.remove(l) }

    @Synchronized
    fun start() {
        if (server != null) return
        val s = try {
            LocalServerSocket(NAME)
        } catch (e: Exception) {
            Log.w(TAG, "ClipPipe bind failed: $e")
            return
        }
        server = s
        Thread({
            while (true) {
                val c = try { s.accept() } catch (e: Exception) { break }
                logLine("module connected")
                Thread({ read(c) }, "clip-pipe").apply { isDaemon = true }.start()
            }
        }, "clip-pipe-accept").apply { isDaemon = true }.start()
        Log.i(TAG, "ClipPipe listening")
    }

    private fun logLine(m: String) {
        runCatching {
            val ctx = appContext ?: return
            java.io.File(ctx.getExternalFilesDir(null) ?: ctx.filesDir, "clip.log")
                .appendText(System.currentTimeMillis().toString() + " " + m + "\n")
        }
    }

    @Volatile var appContext: android.content.Context? = null

    private fun read(c: LocalSocket) {
        try {
            BufferedReader(InputStreamReader(c.inputStream)).use { r ->
                while (true) {
                    val line = r.readLine() ?: break
                    val o = runCatching { JSONObject(line) }.getOrNull() ?: continue
                    if (o.optString("t") != "clip") continue
                    val text = o.optString("text")
                    if (text.isEmpty() || text == echo) continue
                    lastText = text
                    lastTs = o.optLong("ts", System.currentTimeMillis())
                    Log.i(TAG, "clip from module: " + text.length + " chars")
                    logLine("clip " + text.length + " chars: " + text.take(30))
                    listeners.forEach { runCatching { it(text) } }
                }
            }
        } catch (e: Exception) {
            Log.w(TAG, "clip pipe read ended: $e")
        } finally {
            runCatching { c.close() }
        }
    }
}
