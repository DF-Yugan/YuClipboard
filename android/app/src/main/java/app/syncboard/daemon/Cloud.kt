package app.syncboard.daemon

import android.os.Build
import android.util.Base64
import android.util.Log
import org.json.JSONObject
import java.io.BufferedInputStream
import java.io.BufferedOutputStream
import java.io.ByteArrayOutputStream
import java.io.InputStream
import java.net.InetSocketAddress
import java.net.URL
import java.nio.charset.StandardCharsets
import java.security.KeyFactory
import java.security.KeyPairGenerator
import java.security.MessageDigest
import java.security.SecureRandom
import java.security.Signature
import java.security.spec.PKCS8EncodedKeySpec
import javax.net.ssl.HttpsURLConnection
import javax.net.ssl.SNIHostName
import javax.net.ssl.SSLSocket
import javax.net.ssl.SSLSocketFactory
import java.io.File
import java.util.UUID

/**
 * Cloud relay client: HTTP API (enroll / notify / history / settings / mail) and the
 * relay WebSocket that receives pushes from the server. The desktop app has its own
 * implementation; both share the server contract in docs/cloud-relay-and-mail.md.
 */
object Cloud {
    const val API = "https://api.df-yugan.online"
    const val RELAY_URL = "wss://relay.df-yugan.online/ws"
    const val STATUS_URL = "https://status.df-yugan.online"
    private const val TAG = "SyncBoardCloud"
    @Volatile private var outboxDir: File? = null

    fun configureOutbox(dir: File) {
        runCatching { dir.mkdirs() }
        outboxDir = dir
    }

    // ---------- keys ----------

    /** Ed25519 arrived in Android 13 (API 33). */
    fun usable(): Boolean = Build.VERSION.SDK_INT >= 33 && runCatching {
        KeyPairGenerator.getInstance("Ed25519")
    }.isSuccess

    class Keys(val priv: String, val pub: String)

    fun generate(): Keys {
        val kp = KeyPairGenerator.getInstance("Ed25519").generateKeyPair()
        return Keys(
            Base64.encodeToString(kp.private.encoded, Base64.NO_WRAP),
            Base64.encodeToString(kp.public.encoded, Base64.NO_WRAP),
        )
    }

    /** The raw 32-byte public key inside an X.509 SubjectPublicKeyInfo. */
    fun rawPub(x509: String): ByteArray =
        Base64.decode(x509, Base64.NO_WRAP).let { it.copyOfRange(it.size - 32, it.size) }

    fun b64url(bytes: ByteArray): String =
        Base64.encodeToString(bytes, Base64.URL_SAFE or Base64.NO_WRAP or Base64.NO_PADDING)

    fun sha256hex(bytes: ByteArray): String =
        MessageDigest.getInstance("SHA-256").digest(bytes).joinToString("") { "%02x".format(it) }

    private fun sign(priv: String, data: ByteArray): ByteArray {
        val key = KeyFactory.getInstance("Ed25519")
            .generatePrivate(PKCS8EncodedKeySpec(Base64.decode(priv, Base64.NO_WRAP)))
        return Signature.getInstance("Ed25519").run {
            initSign(key)
            update(data)
            sign()
        }
    }

    private fun nonce(): String = b64url(ByteArray(16).also { SecureRandom().nextBytes(it) })

    // ---------- HTTP ----------

    private fun request(method: String, path: String, headers: Map<String, String>, body: ByteArray?): JSONObject {
        val url = URL(API + path)
        val c = url.openConnection() as HttpsURLConnection
        c.requestMethod = method
        c.connectTimeout = 10_000
        c.readTimeout = 15_000
        c.setRequestProperty("Accept", "application/json")
        headers.forEach { (k, v) -> c.setRequestProperty(k, v) }
        if (body != null) {
            c.doOutput = true
            c.setRequestProperty("Content-Type", "application/json")
            c.outputStream.use { it.write(body) }
        }
        val code = c.responseCode
        val stream = if (code in 200..299) c.inputStream else c.errorStream
        val text = stream?.let { readAll(it).toString(StandardCharsets.UTF_8) } ?: ""
        c.disconnect()
        val o = runCatching { JSONObject(text) }.getOrElse { JSONObject().put("ok", false).put("error", JSONObject().put("message", "服务器返回 ${code}")) }
        if (!o.optBoolean("ok")) {
            val e = o.optJSONObject("error")
            throw RuntimeException(e?.optString("message").orEmpty().ifEmpty { "请求失败（$code）" })
        }
        return o.optJSONObject("data") ?: JSONObject()
    }

    private fun signed(method: String, path: String, settings: Settings, pathWithQuery: String, body: ByteArray?): JSONObject {
        val device = settings.cloudDevice ?: throw RuntimeException("尚未绑定设备")
        val priv = settings.cloudPriv ?: throw RuntimeException("设备密钥缺失，请重新绑定")
        val ts = System.currentTimeMillis().toString()
        val n = nonce()
        val base = "$method\n$path\n$ts\n$n\n${sha256hex(body ?: ByteArray(0))}"
        val sig = Base64.encodeToString(sign(priv, base.toByteArray(StandardCharsets.UTF_8)), Base64.NO_WRAP)
        return request(method, pathWithQuery, mapOf(
            "X-Device" to device, "X-Ts" to ts, "X-Nonce" to n, "X-Sig" to sig,
        ), body)
    }

    // ---------- API calls ----------

    fun enroll(keys: Keys, code: String, name: String): String {
        val body = JSONObject()
            .put("pubkey", b64url(rawPub(keys.pub)))
            .put("platform", "android")
            .put("name", name)
            .toString().toByteArray(StandardCharsets.UTF_8)
        val data = request("POST", "/v1/enroll", mapOf("X-Enroll-Code" to code), body)
        return data.getString("device")
    }

    fun postNotif(settings: Settings, pkg: String, app: String, title: String, text: String, ts: Long): Boolean {
        if (!settings.cloudNotif || settings.cloudDevice == null || settings.cloudPriv == null) return false
        if (text.isBlank()) return false
        val event = JSONObject().put("eventId", UUID.randomUUID().toString())
            .put("app", app).put("package", pkg)
            .put("title", title.take(200)).put("text", text.take(2000)).put("ts", ts)
        val file = persist(event)
        val sent = sendEvent(settings, event)
        if (sent) file?.delete()
        return sent
    }

    /** Retries persisted notification events; returns how many were accepted by the relay. */
    fun retryOutbox(settings: Settings): Int {
        if (!settings.cloudNotif || settings.cloudDevice == null || settings.cloudPriv == null) return 0
        val files = outboxDir?.listFiles { f -> f.isFile && f.name.endsWith(".json") }
            ?.sortedBy { it.lastModified() }.orEmpty()
        var sent = 0
        for (f in files) {
            val event = runCatching { JSONObject(f.readText()) }.getOrNull() ?: run {
                f.delete()
                continue
            }
            if (!sendEvent(settings, event)) break
            f.delete()
            sent++
        }
        return sent
    }

    private fun persist(event: JSONObject): File? {
        return runCatching {
            val dir = outboxDir ?: return@runCatching null
            dir.mkdirs()
            val f = File(dir, "${System.currentTimeMillis()}-${UUID.randomUUID()}.json")
            val tmp = File(f.path + ".tmp")
            tmp.writeText(event.toString())
            if (!tmp.renameTo(f)) throw java.io.IOException("outbox rename failed")
            val all = dir.listFiles { x -> x.name.endsWith(".json") }.orEmpty().sortedBy { it.lastModified() }
            for (old in all.dropLast(500)) old.delete()
            val cutoff = System.currentTimeMillis() - 7L * 24 * 3600 * 1000
            all.filter { it.lastModified() < cutoff }.forEach { it.delete() }
            f
        }.getOrNull()
    }

    private fun sendEvent(settings: Settings, event: JSONObject): Boolean {
        val wire = JSONObject(event.toString())
        wire.remove("eventId")
        event.optString("eventId").takeIf { it.isNotEmpty() }?.let { wire.put("event_id", it) }
        val body = wire.toString().toByteArray(StandardCharsets.UTF_8)
        return runCatching { signed("POST", "/v1/notif", settings, "/v1/notif", body) }
            .onSuccess { DaemonLog.i("cloud notif sent to relay") }
            .onFailure { DaemonLog.w("notif upload failed: ${it.message}") }
            .isSuccess
    }

    fun history(settings: Settings, before: Long? = null, limit: Int = 50): JSONObject {
        val q = "/v1/history?limit=$limit" + (before?.let { "&before=$it" } ?: "")
        return signed("GET", "/v1/history", settings, q, null)
    }

    fun clearHistory(settings: Settings) = signed("POST", "/v1/history/clear", settings, "/v1/history/clear", null)

    fun serverSettings(settings: Settings) = signed("GET", "/v1/settings", settings, "/v1/settings", null)

    fun updateServer(settings: Settings, body: JSONObject) =
        signed("POST", "/v1/settings", settings, "/v1/settings", body.toString().toByteArray(StandardCharsets.UTF_8))

    fun mailTest(settings: Settings, user: String, pass: String): JSONObject =
        signed("POST", "/v1/mail/test", settings, "/v1/mail/test",
            JSONObject().put("user", user).put("pass", pass).toString().toByteArray(StandardCharsets.UTF_8))

    fun devices(settings: Settings) = signed("GET", "/v1/devices", settings, "/v1/devices", null)

    // ---------- relay WebSocket ----------

    /**
     * Runs the relay socket until [stop] is set, reconnecting 2s → 8s (a fresh network should be picked up within seconds). [onPush] is called
     * on this thread for server pushes; [onState] reports connection changes.
     */
    fun runSocket(settingsProvider: () -> Settings?, stop: () -> Boolean, onPush: (JSONObject) -> Unit, onState: (Boolean, String?) -> Unit) {
        var backoff = 2_000L
        while (!stop()) {
            val s = settingsProvider()
            if (s == null || s.cloudDevice == null || s.cloudPriv == null) {
                Thread.sleep(2_000)
                continue
            }
            try {
                Socket(s).use { ws ->
                    onState(true, null)
                    backoff = 2_000
                    ws.loop { frame -> handleFrame(ws, frame, onPush) }
                }
            } catch (e: Exception) {
                if (!stop()) {
                    onState(false, e.message)
                    Log.w(TAG, "relay socket: ${e.message}")
                }
            }
            val wait = backoff
            backoff = (backoff * 2).coerceAtMost(8_000)
            var slept = 0L
            while (!stop() && slept < wait) {
                Thread.sleep(200)
                slept += 200
            }
        }
        onState(false, null)
    }

    private fun handleFrame(ws: Socket, frame: String, onPush: (JSONObject) -> Unit) {
        val v = runCatching { JSONObject(frame) }.getOrNull() ?: return
        when (v.optString("t")) {
            "ready" -> Unit
            "ping" -> ws.sendText("{\"t\":\"pong\"}")
            "push" -> {
                val data = v.optJSONObject("data")
                if (data != null) onPush(data)
                v.optString("qid").takeIf { it.isNotEmpty() }?.let { ws.sendText("{\"t\":\"ack\",\"id\":\"$it\"}") }
            }
            "error" -> Log.w(TAG, "server error ${v.optString("code")}: ${v.optString("message")}")
        }
    }

    /** Minimal RFC 6455 client over TLS: one text frame at a time, masked as clients must. */
    private class Socket(private val settings: Settings) : AutoCloseable {
        private var ssl: SSLSocket? = null
        private var input: InputStream? = null
        private var output: BufferedOutputStream? = null

        init {
            val s = (SSLSocketFactory.getDefault() as SSLSocketFactory)
                .createSocket() as SSLSocket
            s.connect(InetSocketAddress("relay.df-yugan.online", 443), 10_000)
            val params = s.sslParameters
            params.serverNames = listOf(SNIHostName("relay.df-yugan.online"))
            s.sslParameters = params
            s.startHandshake()
            ssl = s
            s.soTimeout = 90_000
            input = BufferedInputStream(s.inputStream)
            output = BufferedOutputStream(s.outputStream)
            val key = Base64.encodeToString(ByteArray(16).also { SecureRandom().nextBytes(it) }, Base64.NO_WRAP)
            val device = settings.cloudDevice.orEmpty()
            write("GET /ws?device=$device HTTP/1.1\r\nHost: relay.df-yugan.online\r\nUpgrade: websocket\r\n" +
                "Connection: Upgrade\r\nSec-WebSocket-Key: $key\r\nSec-WebSocket-Version: 13\r\n\r\n")
            val head = readHead()
            if (!head.startsWith("HTTP/1.1 101")) throw RuntimeException("握手失败：${head.lineSequence().firstOrNull()}")
            val ts = System.currentTimeMillis().toString()
            val n = nonce()
            val base = "GET\n/ws\n$ts\n$n\n${sha256hex(ByteArray(0))}"
            val sig = Base64.encodeToString(sign(settings.cloudPriv.orEmpty(), base.toByteArray()), Base64.NO_WRAP)
            sendText(JSONObject().put("t", "auth").put("ts", ts).put("nonce", n).put("sig", sig).toString())
        }

        private fun write(text: String) {
            output?.write(text.toByteArray(StandardCharsets.ISO_8859_1))
            output?.flush()
        }

        private fun readHead(): String {
            val sb = StringBuilder()
            var last4 = ""
            while (true) {
                val b = input?.read() ?: throw RuntimeException("连接已关闭")
                sb.append(b.toChar())
                last4 = (last4 + b.toChar()).takeLast(4)
                if (last4 == "\r\n\r\n") break
            }
            return sb.toString()
        }

        fun sendText(text: String) {
            val payload = text.toByteArray(StandardCharsets.UTF_8)
            val mask = ByteArray(4).also { SecureRandom().nextBytes(it) }
            val out = ByteArrayOutputStream()
            out.write(0x81)
            when {
                payload.size < 126 -> out.write(0x80 or payload.size)
                payload.size < 65536 -> {
                    out.write(0x80 or 126)
                    out.write((payload.size shr 8) and 0xff)
                    out.write(payload.size and 0xff)
                }
                else -> {
                    out.write(0x80 or 127)
                    for (i in 7 downTo 0) out.write(((payload.size.toLong() shr (8 * i)) and 0xff).toInt())
                }
            }
            out.write(mask)
            payload.forEachIndexed { i, b -> out.write((b.toInt() xor mask[i % 4].toInt()) and 0xff) }
            output?.write(out.toByteArray())
            output?.flush()
        }

        private fun readFrame(): String? {
            val b0 = input?.read() ?: return null
            if (b0 < 0) return null
            val b1 = input?.read() ?: return null
            val op = b0 and 0x0f
            var len = (b1 and 0x7f).toLong()
            if (len == 126L) {
                len = ((input?.read() ?: 0).toLong() shl 8) or (input?.read() ?: 0).toLong()
            } else if (len == 127L) {
                len = 0
                repeat(8) { len = (len shl 8) or ((input?.read() ?: 0).toLong() and 0xff) }
            }
            if (len > 1_000_000) throw RuntimeException("帧过大")
            val masked = (b1 and 0x80) != 0
            val mask = ByteArray(4)
            if (masked) input?.read(mask)
            val data = ByteArray(len.toInt())
            var got = 0
            while (got < len) {
                val r = input?.read(data, got, len.toInt() - got) ?: -1
                if (r < 0) return null
                got += r
            }
            if (masked) for (i in data.indices) data[i] = (data[i].toInt() xor mask[i % 4].toInt()).toByte()
            return when (op) {
                0x1 -> String(data, StandardCharsets.UTF_8)
                0x8 -> null
                0x9 -> { sendPong(data); readFrame() }
                else -> readFrame()
            }
        }

        private fun sendPong(data: ByteArray) {
            val mask = ByteArray(4).also { SecureRandom().nextBytes(it) }
            val frame = ByteArrayOutputStream()
            frame.write(0x8A); frame.write(0x80 or data.size); frame.write(mask)
            data.forEachIndexed { i, b -> frame.write((b.toInt() xor mask[i % 4].toInt()) and 0xff) }
            output?.write(frame.toByteArray()); output?.flush()
        }

        fun loop(onText: (String) -> Unit) {
            while (true) {
                val t = readFrame() ?: throw RuntimeException("中继断开")
                onText(t)
            }
        }

        override fun close() {
            runCatching { sendText("{\"t\":\"close\"}") }
            runCatching { ssl?.close() }
        }
    }

    private fun readAll(input: InputStream): ByteArray {
        val out = ByteArrayOutputStream()
        val buf = ByteArray(8192)
        while (true) {
            val n = input.read(buf)
            if (n < 0) break
            out.write(buf, 0, n)
        }
        return out.toByteArray()
    }

    /** Pops a notification on the phone through the app, whose context may post it. */
    fun notifyPhone(title: String, text: String, code: String = "") {
        runCatching {
            val cmd = mutableListOf(
                "am", "broadcast", "-a", "app.syncboard.CLOUD_NOTIFY",
                // The package flag is what wakes the receiver under MIUI; without it
                // the broadcast completes but nothing is shown.
                "-p", "app.syncboard",
                "--es", "title", title.take(60),
                "--es", "text", text.take(400),
            )
            if (code.isNotEmpty()) {
                cmd += listOf("--es", "code", code)
            }
            ProcessBuilder(cmd).redirectErrorStream(true).start().inputStream.close()
        }.onFailure { Log.w(TAG, "notification broadcast failed", it) }
    }
}
