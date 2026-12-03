package app.syncboard.xposed

import android.content.ContentProvider
import android.content.ContentValues
import android.content.Intent
import android.net.Uri
import de.robv.android.xposed.XC_MethodHook
import de.robv.android.xposed.XposedBridge
import de.robv.android.xposed.XposedHelpers
import java.io.File
import java.text.SimpleDateFormat
import java.util.Date
import java.util.Locale

/**
 * Captures incoming SMS where the telephony provider writes the inbox row. Running in the
 * provider process avoids a second app/root daemon and does not need READ_SMS in the UI app.
 */
object SmsCapture {
    const val ACTION = "app.syncboard.SMS_CAPTURE"
    const val EXTRA_ADDRESS = "address"
    const val EXTRA_BODY = "body"
    const val EXTRA_TIME = "ts"

    private const val SYSTEM_UI = "com.android.systemui"
    private val TYPES = listOf(
        "com.android.providers.telephony.SmsProvider",
        "com.android.providers.telephony.TelephonyProvider",
    )
    @Volatile private var installed = false

    @Synchronized
    fun install(classLoader: ClassLoader) {
        if (installed) return
        var count = 0
        for (name in TYPES) {
            val clazz = runCatching { XposedHelpers.findClass(name, classLoader) }.getOrNull() ?: continue
            val methods = clazz.declaredMethods.filter {
                it.name == "insert" && it.parameterTypes.firstOrNull() == Uri::class.java
            }
            for (method in methods) {
                XposedBridge.hookMethod(method, object : XC_MethodHook() {
                    override fun afterHookedMethod(param: MethodHookParam) {
                        val values = param.args.firstOrNull { it is ContentValues } as? ContentValues ?: return
                        capture(param.thisObject, values)
                    }
                })
                count++
            }
        }
        installed = count > 0
        log("SMS provider hook installed=$installed methods=$count")
    }

    private fun capture(provider: Any, values: ContentValues) {
        if (values.getAsInteger("type") != 1) return
        val body = values.getAsString("body").orEmpty()
        if (body.isBlank()) return
        val date = values.getAsLong("date") ?: System.currentTimeMillis()
        if (date < System.currentTimeMillis() - 10 * 60_000) return
        val address = values.getAsString("address").orEmpty()
        val ctx = runCatching { (provider as ContentProvider).context }.getOrNull() ?: return
        val i = Intent(ACTION).setPackage(SYSTEM_UI)
            .putExtra(EXTRA_ADDRESS, address.take(100))
            .putExtra(EXTRA_BODY, body.take(4000))
            .putExtra(EXTRA_TIME, date)
        runCatching { ctx.sendBroadcast(i) }
            .onSuccess { log("SMS captured from $address, ${body.length} chars, broadcast sent") }
            .onFailure { log("SMS capture broadcast failed: ${it.message}") }
    }

    private fun log(msg: String) {
        SystemUiEngine.log(msg)
        runCatching {
            val line = "${SimpleDateFormat("MM-dd HH:mm:ss.SSS", Locale.US).format(Date())} $msg\n"
            File("/data/local/tmp/yuclipboard-provider.log").appendText(line)
        }
    }
}
