package app.syncboard.xposed

import android.content.BroadcastReceiver
import android.content.ClipData
import android.content.ClipDescription
import android.content.ClipboardManager
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.media.AudioManager
import android.os.Build
import android.os.PowerManager
import android.os.StatFs
import android.os.SystemClock
import android.view.KeyEvent
import org.json.JSONObject
import app.syncboard.daemon.ClipboardBridge
import java.io.File

/**
 * Phone controls the PC asks for (protocol §9), executed inside SystemUI.
 *
 * They run here, not in the app, because the app process may not: `input keyevent` and
 * `dumpsys battery` are refused by SELinux, and a background app cannot start an activity
 * or put the phone to sleep. SystemUI is the system uid, always running, and already holds
 * exactly the managers these need.
 *
 * The request comes as an explicit broadcast from the app and the answer goes back the
 * same way; both are fire-and-forget, the app waits on the rid.
 */
object DeviceOpsModule {
    const val ACTION_REQ = "app.syncboard.DEVICE_REQ"
    const val ACTION_RES = "app.syncboard.DEVICE_RES"

    private var registered = false

    /** Execute a phone-control request directly when the engine already runs in SystemUI. */
    fun execute(ctx: Context, req: JSONObject): JSONObject = run(ctx, req)

    fun register(ctx: Context) {
        if (registered) return
        registered = true
        runCatching {
            val filter = IntentFilter(ACTION_REQ)
            if (Build.VERSION.SDK_INT >= 33) ctx.registerReceiver(receiver, filter, Context.RECEIVER_EXPORTED)
            else @Suppress("UnspecifiedRegisterReceiverFlag") ctx.registerReceiver(receiver, filter)
            SystemUiEngine.log("device ops receiver registered")
        }.onFailure { SystemUiEngine.log("device ops receiver failed: ${it.message}") }
    }

    private val receiver = object : BroadcastReceiver() {
        override fun onReceive(c: Context, i: Intent) {
            val rid = i.getStringExtra("rid") ?: return
            val req = runCatching { JSONObject(i.getStringExtra("req") ?: return) }.getOrNull() ?: return
            val res = runCatching { run(c, req) }.getOrElse {
                SystemUiEngine.log("device op ${req.optString("op")} failed: ${it.message}")
                JSONObject().put("ok", false).put("error", it.message ?: it.javaClass.simpleName)
            }
            SystemUiEngine.log("device op ${req.optString("op")} done: ${res.toString().take(1200)}")
            runCatching {
                c.sendBroadcast(
                    Intent(ACTION_RES).setPackage("app.syncboard")
                        .putExtra("rid", rid).putExtra("res", res.toString())
                )
            }
        }
    }

    private fun run(ctx: Context, req: JSONObject): JSONObject = when (req.optString("op")) {
        "status" -> status(ctx)
        "media" -> if (req.optString("action") == "lock") lock(ctx) else media(ctx, req.optString("action"))
        "open" -> open(ctx, req.optString("url"))
        "clip" -> setClip(ctx, req.optString("text"))
        "clipread" -> readClip(ctx)
        "clipimage" -> setImageClip(ctx, req.optString("path"))
        "clipuri" -> setUriClip(ctx, req.optString("uri"))
        else -> throw IllegalArgumentException("不支持")
    }

    /**
     * Writes the clipboard from SystemUI. The daemon and the app are background processes
     * and Android 10+ refuses their `setPrimaryClip` silently, while SystemUI runs as the
     * system uid and is always allowed to.
     */
    private fun setClip(ctx: Context, text: String): JSONObject {
        if (text.isEmpty()) throw IllegalArgumentException("空内容")
        if (locked(ctx)) return queueWhileLocked(ctx, text = text, imagePath = null)
        val cm = ctx.getSystemService(Context.CLIPBOARD_SERVICE) as? ClipboardManager
            ?: throw IllegalStateException("没有剪贴板")
        // 同步写：只有写在本线程才能立刻回读，确认 HyperOS 没把写入丢掉。
        val err = runCatching { cm.setPrimaryClip(ClipData.newPlainText("YSync", text)) }
            .exceptionOrNull()
        if (err != null) {
            SystemUiEngine.log("set clip failed: ${err.message}")
            return JSONObject().put("ok", false).put("error", err.message ?: err.javaClass.simpleName)
        }
        val back = runCatching {
            cm.primaryClip?.takeIf { it.itemCount > 0 }?.getItemAt(0)?.coerceToText(ctx)?.toString()
        }.getOrNull().orEmpty()
        if (back != text) SystemUiEngine.log("set clip not applied: wanted $text, read ${back.ifEmpty { "-" }}")
        return JSONObject().put("ok", true).put("applied", back == text)
    }

    /** 读回剪贴板：用来确认写入真的生效（MIUI 有时会静默丢弃后台写入）。 */
    private fun readClip(ctx: Context): JSONObject {
        val cm = ctx.getSystemService(Context.CLIPBOARD_SERVICE) as? ClipboardManager
            ?: throw IllegalStateException("没有剪贴板")
        val clip = runCatching { cm.primaryClip?.takeIf { it.itemCount > 0 } }.getOrNull()
        val item = runCatching { clip?.getItemAt(0) }.getOrNull()
        val uri = runCatching { item?.uri?.toString() }.getOrNull().orEmpty()
        val text = if (uri.isEmpty()) {
            runCatching { item?.coerceToText(ctx)?.toString() }.getOrNull().orEmpty()
        } else ""
        val types = runCatching {
            (0 until (clip?.description?.mimeTypeCount ?: 0)).map { clip!!.description.getMimeType(it) }
        }.getOrDefault(emptyList())
        val uriObj = item?.uri
        val providerType = uriObj?.let { runCatching { ctx.contentResolver.getType(it) }.getOrNull() }.orEmpty()
        val meta = if (uriObj != null) {
            runCatching {
                ctx.contentResolver.query(
                    uriObj,
                    arrayOf(android.provider.OpenableColumns.DISPLAY_NAME, android.provider.OpenableColumns.SIZE),
                    null, null, null,
                )?.use { c ->
                    if (c.moveToFirst()) JSONObject()
                        .put("name", c.getString(0).orEmpty())
                        .put("size", c.getLong(1))
                    else null
                }
            }.getOrNull() ?: JSONObject()
        } else JSONObject()
        val extras = JSONObject()
        clip?.description?.extras?.keySet()?.forEach { key ->
            extras.put(key, clip.description.extras.get(key)?.toString().orEmpty())
        }
        return JSONObject().put("ok", true).put("text", text.take(60)).put("uri", uri)
            .put("mime", types.firstOrNull().orEmpty())
            .put("mimeTypes", org.json.JSONArray(types))
            .put("label", clip?.description?.label?.toString().orEmpty())
            .put("providerType", providerType)
            .put("meta", meta)
            .put("extras", extras)
    }

    /**
     * Puts an image on the clipboard: imports the file into MediaStore (so the URI outlives this
     * call) and sets a content:// URI clip, which is what WeChat/QQ accept when pasting.
     */
    private fun setImageClip(ctx: Context, path: String): JSONObject {
        if (path.isEmpty()) throw IllegalArgumentException("空路径")
        if (locked(ctx)) return queueWhileLocked(ctx, text = null, imagePath = path)
        val file = java.io.File(path)
        if (!file.canRead()) throw IllegalStateException("读不到图片")
        val resolver = ctx.contentResolver
        val values = android.content.ContentValues().apply {
            put(android.provider.MediaStore.Images.Media.DISPLAY_NAME, "clip-${System.currentTimeMillis()}.png")
            put(android.provider.MediaStore.Images.Media.MIME_TYPE, "image/png")
            put(android.provider.MediaStore.Images.Media.RELATIVE_PATH, ClipboardBridge.ALBUM_PATH)
            put(android.provider.MediaStore.Images.Media.IS_PENDING, 1)
        }
        val uri = resolver.insert(android.provider.MediaStore.Images.Media.EXTERNAL_CONTENT_URI, values)
            ?: throw IllegalStateException("相册插入失败")
        runCatching {
            resolver.openOutputStream(uri)?.use { out -> file.inputStream().use { it.copyTo(out) } }
        }.onFailure {
            runCatching { resolver.delete(uri, null, null) }
            throw it
        }
        values.clear()
        values.put(android.provider.MediaStore.Images.Media.IS_PENDING, 0)
        resolver.update(uri, values, null, null)
        val cm = ctx.getSystemService(Context.CLIPBOARD_SERVICE) as? ClipboardManager
            ?: throw IllegalStateException("没有剪贴板")
        val err = runCatching { cm.setPrimaryClip(ClipData.newUri(resolver, "YSync", uri)) }.exceptionOrNull()
        if (err != null) {
            SystemUiEngine.log("set image clip failed: ${err.message}")
            return JSONObject().put("ok", false).put("error", err.message ?: err.javaClass.simpleName)
        }
        SystemUiEngine.log("set image clip: $uri")
        return JSONObject().put("ok", true).put("uri", uri.toString())
    }


    /**
     * Puts an image on the clipboard from SystemUI, by the content:// URI the app already serves
     * (its private cache). HyperOS denies background `setPrimaryClip` to the app process, and a
     * MediaStore copy would leave a second file behind; the provider grants the pasting app
     * temporary read access through the clipboard itself.
     */
    private fun setUriClip(ctx: Context, uriText: String): JSONObject {
        if (uriText.isEmpty()) throw IllegalArgumentException("空 URI")
        if (locked(ctx)) return queueWhileLocked(ctx, text = null, imagePath = "@uri:" + uriText)
        val uri = android.net.Uri.parse(uriText)
        val resolver = ctx.contentResolver
        val mime = runCatching { resolver.getType(uri) }.getOrNull() ?: "image/png"
        val base = ClipData.newUri(resolver, "YSync", uri)
        val mimes = buildList {
            for (i in 0 until base.description.mimeTypeCount) add(base.description.getMimeType(i))
            add("image/*")
            if (mime.isNotEmpty()) add(mime)
        }.distinct().toTypedArray()
        val clip = ClipData(ClipDescription("YSync", mimes), base.getItemAt(0))
        val cm = ctx.getSystemService(Context.CLIPBOARD_SERVICE) as? ClipboardManager
            ?: throw IllegalStateException("没有剪贴板")
        val err = runCatching { cm.setPrimaryClip(clip) }.exceptionOrNull()
        if (err != null) {
            SystemUiEngine.log("set uri clip failed: ${err.message}")
            return JSONObject().put("ok", false).put("error", err.message ?: err.javaClass.simpleName)
        }
        SystemUiEngine.log("set uri clip: $uri")
        return JSONObject().put("ok", true).put("uri", uri.toString())
    }

    /** HyperOS silently drops clipboard writes while the screen is locked, so queue them. */
    private fun locked(ctx: Context): Boolean {
        val km = ctx.getSystemService(Context.KEYGUARD_SERVICE) as? android.app.KeyguardManager
        val pm = ctx.getSystemService(Context.POWER_SERVICE) as? android.os.PowerManager
        return km?.isKeyguardLocked == true || pm?.isInteractive == false
    }

    @Volatile private var pendingText: String? = null
    @Volatile private var pendingImage: String? = null
    @Volatile private var pendingRegistered = false

    private fun queueWhileLocked(ctx: Context, text: String?, imagePath: String?): JSONObject {
        if (!pendingRegistered) {
            pendingRegistered = true
            runCatching {
                val r = object : android.content.BroadcastReceiver() {
                    override fun onReceive(c: Context, i: Intent) {
                        val t = pendingText.also { pendingText = null }
                        val p = pendingImage.also { pendingImage = null }
                        runCatching { if (t != null) setClip(c, t) }
                            .onFailure { SystemUiEngine.log("deferred clip failed: ${it.message}") }
                        runCatching {
                            if (p != null) {
                                if (p.startsWith("@uri:")) setUriClip(c, p.removePrefix("@uri:")) else setImageClip(c, p)
                            }
                        }
                            .onFailure { SystemUiEngine.log("deferred image failed: ${it.message}") }
                    }
                }
                if (android.os.Build.VERSION.SDK_INT >= 33)
                    ctx.registerReceiver(r, android.content.IntentFilter(Intent.ACTION_USER_PRESENT), Context.RECEIVER_EXPORTED)
                else @Suppress("UnspecifiedRegisterReceiverFlag")
                    ctx.registerReceiver(r, android.content.IntentFilter(Intent.ACTION_USER_PRESENT))
            }.onFailure { SystemUiEngine.log("pending clip receiver failed: ${it.message}") }
        }
        if (text != null) pendingText = text else pendingImage = imagePath
        SystemUiEngine.log("clip deferred until unlock")
        return JSONObject().put("ok", true).put("deferred", true)
    }

    private fun ok() = JSONObject().put("ok", true)

    /** Battery, charging state, temperature, storage — no receiver kept registered. */
    private fun status(ctx: Context): JSONObject {
        val bm = ctx.getSystemService(Context.BATTERY_SERVICE) as? android.os.BatteryManager
        val batt = runCatching { ctx.registerReceiver(null, IntentFilter(Intent.ACTION_BATTERY_CHANGED)) }.getOrNull()
        val level = batt?.getIntExtra(android.os.BatteryManager.EXTRA_LEVEL, -1) ?: -1
        val scale = batt?.getIntExtra(android.os.BatteryManager.EXTRA_SCALE, -1)?.takeIf { it > 0 } ?: 100
        val st = batt?.getIntExtra(android.os.BatteryManager.EXTRA_STATUS, -1)
        val plugged = (batt?.getIntExtra(android.os.BatteryManager.EXTRA_PLUGGED, 0) ?: 0) != 0
        val temp = batt?.getIntExtra(android.os.BatteryManager.EXTRA_TEMPERATURE, Int.MIN_VALUE)?.takeIf { it != Int.MIN_VALUE }
        val fs = runCatching { StatFs(android.os.Environment.getExternalStorageDirectory().path) }.getOrNull()
        return ok()
            .put("model", Build.MODEL).put("android", Build.VERSION.RELEASE)
            .put("battery", if (level >= 0) level * 100 / scale else bm?.getIntProperty(android.os.BatteryManager.BATTERY_PROPERTY_CAPACITY) ?: JSONObject.NULL)
            .put("charging", plugged && st != android.os.BatteryManager.BATTERY_STATUS_FULL)
            .put("full", st == android.os.BatteryManager.BATTERY_STATUS_FULL)
            .put("temp", temp?.let { it / 10.0 } ?: JSONObject.NULL)
            .put("storageTotal", fs?.totalBytes ?: 0).put("storageFree", fs?.availableBytes ?: 0)
    }

    private fun media(ctx: Context, action: String): JSONObject {
        val am = ctx.getSystemService(Context.AUDIO_SERVICE) as? AudioManager ?: throw IllegalStateException("no audio")
        val adjust = mapOf(
            "volumeUp" to AudioManager.ADJUST_RAISE, "volumeDown" to AudioManager.ADJUST_LOWER,
            "mute" to AudioManager.ADJUST_TOGGLE_MUTE,
        )[action]
        if (adjust != null) {
            am.adjustStreamVolume(AudioManager.STREAM_MUSIC, adjust, AudioManager.FLAG_SHOW_UI)
            return ok().put("volume", am.getStreamVolume(AudioManager.STREAM_MUSIC))
                .put("max", am.getStreamMaxVolume(AudioManager.STREAM_MUSIC))
        }
        val code = mapOf(
            "playPause" to KeyEvent.KEYCODE_MEDIA_PLAY_PAUSE, "next" to KeyEvent.KEYCODE_MEDIA_NEXT,
            "previous" to KeyEvent.KEYCODE_MEDIA_PREVIOUS,
        )[action] ?: throw IllegalArgumentException("未知操作")
        am.dispatchMediaKeyEvent(KeyEvent(KeyEvent.ACTION_DOWN, code))
        am.dispatchMediaKeyEvent(KeyEvent(KeyEvent.ACTION_UP, code))
        return ok()
    }

    /** Sleeps the screen. The app cannot do this from the background. */
    fun lock(ctx: Context): JSONObject {
        val pm = ctx.getSystemService(Context.POWER_SERVICE) as? PowerManager ?: throw IllegalStateException("no power")
        // goToSleep(long) is @hide; the module runs as the system uid, so it is callable.
        val m = pm.javaClass.getMethod("goToSleep", Long::class.javaPrimitiveType)
        m.invoke(pm, SystemClock.uptimeMillis())
        return ok()
    }

    private fun open(ctx: Context, url: String): JSONObject {
        if (!(url.startsWith("http://") || url.startsWith("https://"))) throw IllegalArgumentException("只能打开网页链接")
        ctx.startActivity(Intent(Intent.ACTION_VIEW, android.net.Uri.parse(url)).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
        return ok()
    }
}
