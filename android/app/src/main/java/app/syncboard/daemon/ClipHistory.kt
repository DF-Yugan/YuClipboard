package app.syncboard.daemon

import org.json.JSONArray
import org.json.JSONObject
import java.io.File
import java.util.concurrent.atomic.AtomicLong

/**
 * Small, local-only text clipboard history for the phone UI. It never leaves the device and
 * excludes notification/mail verification codes because those are not ordinary clipboard use.
 */
class ClipHistory(private val file: File) {
    private val lock = Any()
    private val next = AtomicLong(1)
    private val items = ArrayDeque<JSONObject>()

    init {
        load()
    }

    fun record(text: String) {
        val value = text.trim()
        if (value.isEmpty() || value.length > MAX_TEXT) return
        synchronized(lock) {
            prune()
            items.removeAll { it.optString("text") == value }
            val now = System.currentTimeMillis()
            val id = maxOf(now * 1000, next.getAndIncrement())
            items.addFirst(JSONObject().put("id", id).put("text", value).put("at", now))
            while (items.size > MAX_ITEMS) items.removeLast()
            persist()
        }
    }

    fun snapshot(): JSONObject = synchronized(lock) {
        prune()
        JSONObject().put("schema", 1).put("items", JSONArray(items.map { JSONObject(it.toString()) }))
    }

    fun get(id: Long): String? = synchronized(lock) {
        items.firstOrNull { it.optLong("id") == id }?.optString("text")
    }

    fun clear() = synchronized(lock) {
        items.clear()
        persist()
    }

    private fun load() {
        runCatching {
            val root = JSONObject(file.readText())
            if (root.optInt("schema") != 1) return
            val a = root.optJSONArray("items") ?: return
            for (i in 0 until a.length()) {
                val item = a.optJSONObject(i) ?: continue
                val text = item.optString("text")
                if (text.isBlank() || text.length > MAX_TEXT) continue
                items.addLast(item)
                next.updateAndGet { n -> maxOf(n, item.optLong("id") + 1) }
            }
            prune()
        }
    }

    private fun prune() {
        val cutoff = System.currentTimeMillis() - TTL_MS
        items.removeAll { it.optLong("at") < cutoff }
        while (items.size > MAX_ITEMS) items.removeLast()
    }

    private fun persist() {
        runCatching {
            file.parentFile?.mkdirs()
            val tmp = File(file.path + ".tmp")
            tmp.writeText(snapshot().toString())
            if (!tmp.renameTo(file)) {
                file.delete()
                if (!tmp.renameTo(file)) {
                    file.writeText(tmp.readText())
                    tmp.delete()
                }
            }
        }
    }

    companion object {
        private const val MAX_ITEMS = 30
        private const val MAX_TEXT = 20_000
        private const val TTL_MS = 24 * 60 * 60 * 1000L
    }
}
