package app.syncboard.daemon

import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.os.Build
import android.util.Log
import org.json.JSONObject
import java.util.concurrent.CompletableFuture
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.TimeUnit

/**
 * Asks the LSPosed module inside SystemUI to do the things the app cannot
 * (battery/storage status, media keys, locking, opening links). See
 * [app.syncboard.xposed.DeviceOpsModule]. Falls back to the old direct path only when the
 * module does not answer, so the app still works on a phone without it.
 */
object DeviceClient {
    private const val TAG = "SyncBoard"
    private const val ACTION_REQ = "app.syncboard.DEVICE_REQ"
    private const val ACTION_RES = "app.syncboard.DEVICE_RES"
    private const val SYSTEMUI = "com.android.systemui"
    private const val TIMEOUT_S = 5L

    private val waiters = ConcurrentHashMap<String, CompletableFuture<JSONObject>>()
    @Volatile private var registered = false

    private val receiver = object : BroadcastReceiver() {
        override fun onReceive(c: Context, i: Intent) {
            val rid = i.getStringExtra("rid") ?: return
            val f = waiters.remove(rid) ?: return
            val res = runCatching { JSONObject(i.getStringExtra("res") ?: "") }.getOrNull()
            if (res != null) f.complete(res) else f.completeExceptionally(IllegalStateException("bad result"))
        }
    }

    /** Writes a text clip through SystemUI (the app cannot do it in the background). */
    fun setClip(ctx: Context, text: String): Boolean =
        send(ctx, JSONObject().put("op", "clip").put("text", text))

    /**
     * Puts an image on the clipboard through SystemUI, by the content:// URI our own
     * [app.syncboard.ipc.ClipProvider] already serves. The app process cannot set the
     * clipboard in the background; the module can, and the clipboard grants the pasting
     * app read access to the URI.
     */
    fun setClipUri(ctx: Context, uri: String): Boolean =
        send(ctx, JSONObject().put("op", "clipuri").put("uri", uri))

    private fun ensureRegistered(ctx: Context) {
        if (registered) return
        synchronized(this) {
            if (registered) return
            runCatching {
                val filter = IntentFilter(ACTION_RES)
                if (Build.VERSION.SDK_INT >= 33) ctx.registerReceiver(receiver, filter, Context.RECEIVER_EXPORTED)
                else @Suppress("UnspecifiedRegisterReceiverFlag") ctx.registerReceiver(receiver, filter)
                registered = true
            }.onFailure { Log.w(TAG, "device client receiver failed: ${it.message}") }
        }
    }

    /**
     * Sends [req] to SystemUI without waiting for the answer.
     *
     * A root `app_process` daemon never receives the [ACTION_RES] reply, so callers that only
     * care that the module *performs* the op (clipboard writes) use this instead of [run].
     */
    fun send(ctx: Context, req: JSONObject): Boolean = runCatching {
        val rid = java.util.UUID.randomUUID().toString()
        ctx.sendBroadcast(
            Intent(ACTION_REQ).setPackage(SYSTEMUI)
                .putExtra("rid", rid).putExtra("req", req.toString()),
        )
        true
    }.getOrElse {
        Log.w(TAG, "device client send failed: ${it.message}")
        false
    }

    /** Runs [req] in SystemUI; throws [OpError] on timeout so the caller can fall back. */
    fun run(ctx: Context, req: JSONObject): JSONObject {        ensureRegistered(ctx)
        val rid = java.util.UUID.randomUUID().toString()
        val f = CompletableFuture<JSONObject>()
        waiters[rid] = f
        try {
            val i = Intent(ACTION_REQ).setPackage(SYSTEMUI)
                .putExtra("rid", rid).putExtra("req", req.toString())
            ctx.sendBroadcast(i)
            return f.get(TIMEOUT_S, TimeUnit.SECONDS)
        } catch (e: Exception) {
            waiters.remove(rid)
            throw FileOps.OpError("手机模块没有响应（${e.javaClass.simpleName}）")
        }
    }
}
