package app.syncboard.daemon

import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.util.Log
import java.io.ByteArrayOutputStream
import java.io.File

/**
 * Keeps the images that arrived from a PC on disk, so they are still there after the app has
 * been closed (and can be shown as a preview before the original is fetched).
 *
 * - `img-<hash>.png`       the original, exactly as it was received
 * - `img-<hash>.thumb.jpg` a small preview, made once
 *
 * Nothing is written to the gallery. Files older than [Settings.imageRetainDays] and the
 * oldest beyond [Settings.imageCacheMb] are deleted; the newest file is always kept.
 */
class ImageStore(private val dir: File, private val settings: () -> Settings) {
    private val tag = "syncboard-clip"

    companion object {
        private const val THUMB_MAX = 480
        private const val SWEEP_EVERY_MS = 10 * 60 * 1000L
    }

    @Volatile private var lastSweep = 0L

    /** Stores [png] under the clip's sha256 [hash]; returns the original file. */
    fun put(png: ByteArray, hash: String): File? = runCatching {
        dir.mkdirs()
        val full = File(dir, "img-$hash.png")
        if (!full.exists()) writeAtomic(full, png)
        val thumb = thumbPath(hash)
        if (!thumb.exists() || thumb.lastModified() < full.lastModified()) makeThumb(full, thumb)
        sweepIfDue()
        full
    }.onFailure { Log.w(tag, "image store put failed: ${it.message}") }.getOrNull()

    fun thumbPath(hash: String) = File(dir, "img-$hash.thumb.jpg")

    fun totalBytes(): Long = dir.listFiles()?.sumOf { it.length() } ?: 0L

    fun count(): Int = dir.listFiles()?.count { it.name.endsWith(".png") } ?: 0

    fun clearAll(): Long {
        val freed = totalBytes()
        dir.listFiles()?.forEach { it.delete() }
        return freed
    }

    /** Deletes old and excess images; safe to call from any thread, cheap when nothing to do. */
    fun cleanup() {
        val files = dir.listFiles() ?: return
        val s = settings()
        val now = System.currentTimeMillis()
        val keepMs = s.imageRetainDays.toLong() * 24 * 3600 * 1000
        var removed = 0
        if (keepMs > 0) {
            files.filter { now - it.lastModified() > keepMs }.forEach { if (it.delete()) removed++ }
        }
        val cap = s.imageCacheMb.toLong() * 1024 * 1024
        if (cap > 0) {
            val left = dir.listFiles()?.filter { !it.name.endsWith(".thumb.jpg") }?.sortedBy { it.lastModified() } ?: emptyList()
            var total = left.sumOf { it.length() }
            for (f in left) {
                if (total <= cap) break
                val size = f.length()
                if (f.delete()) { removed++; total -= size }
                val hash = f.name.removePrefix("img-").removeSuffix(".png")
                thumbPath(hash).delete()
            }
        }
        if (removed > 0) Log.i(tag, "image cache swept: $removed files, ${totalBytes()} bytes left")
    }

    private fun sweepIfDue() {
        val now = System.currentTimeMillis()
        if (now - lastSweep < SWEEP_EVERY_MS) return
        lastSweep = now
        cleanup()
    }

    private fun makeThumb(full: File, thumb: File) {
        runCatching {
            val b = BitmapFactory.decodeFile(full.path) ?: return
            val scale = THUMB_MAX.toFloat() / maxOf(b.width, b.height)
            val out = if (scale >= 1f) b else Bitmap.createScaledBitmap(
                b, maxOf(1, (b.width * scale).toInt()), maxOf(1, (b.height * scale).toInt()), true,
            )
            val bytes = ByteArrayOutputStream().use { o ->
                out.compress(Bitmap.CompressFormat.JPEG, 80, o)
                o.toByteArray()
            }
            if (out !== b) out.recycle()
            b.recycle()
            writeAtomic(thumb, bytes)
        }.onFailure { Log.w(tag, "thumb failed for ${full.name}: ${it.message}") }
    }

    private fun writeAtomic(file: File, bytes: ByteArray) {
        val tmp = File(file.path + ".tmp")
        tmp.writeBytes(bytes)
        if (!tmp.renameTo(file)) {
            file.delete()
            if (!tmp.renameTo(file)) throw java.io.IOException("rename failed: ${file.path}")
        }
    }
}
