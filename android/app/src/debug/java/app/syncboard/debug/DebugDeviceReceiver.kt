package app.syncboard.debug

import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import app.syncboard.daemon.DeviceClient
import org.json.JSONObject

/** Debug-only helper for adb tests without shell-quoting JSON. */
class DebugDeviceReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        val req = JSONObject().put("op", intent.getStringExtra("op") ?: return)
        for (key in listOf("text", "path", "uri")) {
            intent.getStringExtra(key)?.let { req.put(key, it) }
        }
        Thread {
            runCatching { DeviceClient.run(context, req) }
        }.start()
    }
}
