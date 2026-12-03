package app.syncboard.ipc

import org.json.JSONObject
import java.io.File
import java.net.HttpURLConnection
import java.net.URL
import java.security.MessageDigest

/** Releases and update metadata served by the project's own relay domain. */
object Releases {
    private const val BASE = "https://api.df-yugan.online"
    private data class Info(val version: String, val url: String, val sha256: String, val page: String)

    @Volatile private var cached: Info? = null

    fun versionTuple(v: String) = v.split(Regex("[^0-9]+")).filter { it.isNotEmpty() }.map { it.toInt() }

    fun isNewer(latest: String, current: String): Boolean {
        val a = versionTuple(latest)
        val b = versionTuple(current)
        for (i in 0 until maxOf(a.size, b.size)) {
            val d = a.getOrElse(i) { 0 } - b.getOrElse(i) { 0 }
            if (d != 0) return d > 0
        }
        return false
    }

    fun latestVersion(): String = info().version

    fun apkName(version: String) = "YuClipboard-$version.apk"

    fun apkUrl(version: String) = info(version).url

    fun pageUrl(version: String) = info(version).page.ifEmpty { BASE }

    fun downloadApk(
        version: String,
        into: File,
        onProgress: (done: Long, total: Long) -> Unit = { _, _ -> },
    ) {
        require(version.matches(Regex("[0-9.]+"))) { "bad version" }
        val info = info(version)
        val want = info.sha256.lowercase()
        require(want.matches(Regex("[0-9a-f]{64}"))) { "更新清单缺少 SHA-256" }
        val md = MessageDigest.getInstance("SHA-256")
        val conn = connect(info.url)
        val total = conn.contentLengthLong
        into.parentFile?.mkdirs()
        conn.inputStream.use { input ->
            into.outputStream().use { out ->
                val buf = ByteArray(256 * 1024)
                var done = 0L
                var reported = 0L
                onProgress(0, total)
                while (true) {
                    val n = input.read(buf)
                    if (n < 0) break
                    md.update(buf, 0, n)
                    out.write(buf, 0, n)
                    done += n
                    val now = System.currentTimeMillis()
                    if (now - reported >= 250) {
                        reported = now
                        onProgress(done, total)
                    }
                }
                onProgress(done, total)
            }
        }
        val got = md.digest().joinToString("") { "%02x".format(it) }
        if (got != want) {
            into.delete()
            error("下载的安装包校验失败，请重试")
        }
    }

    private fun info(version: String? = null): Info {
        cached?.let { if (version == null || it.version == version) return it }
        val conn = connect("$BASE/v1/update?platform=android")
        val text = conn.inputStream.bufferedReader().use { it.readText() }
        val data = JSONObject(text).getJSONObject("data")
        val latest = data.optString("version").takeIf { it.matches(Regex("[0-9.]+")) }
            ?: return Info("0.0.0", "", "", BASE)
        val result = Info(
            latest,
            data.optString("url"),
            data.optString("sha256"),
            data.optString("page"),
        )
        require(result.url.startsWith("https://")) { "更新地址无效" }
        cached = result
        if (version != null && version != latest) error("请求的版本不是当前发布版本")
        return result
    }

    private fun connect(url: String) = (URL(url).openConnection() as HttpURLConnection).apply {
        connectTimeout = 15_000
        readTimeout = 30_000
    }
}
