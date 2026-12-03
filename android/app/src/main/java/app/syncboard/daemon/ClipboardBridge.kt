package app.syncboard.daemon

import android.content.ClipData
import android.content.ClipDescription
import android.content.ClipboardManager
import android.content.Context
import android.content.Intent
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.net.Uri
import android.os.Handler
import android.os.Looper
import android.os.PowerManager
import android.app.KeyguardManager
import android.util.Log
import app.syncboard.proto.Crypto
import java.io.ByteArrayOutputStream
import java.io.File
import java.security.MessageDigest

/** Local clipboard content, as seen by the sync engine. */
sealed class Clip {
    abstract val hash: String

    class Text(val text: String) : Clip() {
        override val hash: String by lazy { Crypto.sha256(text.toByteArray()).toHexString() }
    }

    /** PNG bytes. */
    class Image(val png: ByteArray) : Clip() {
        override val hash: String by lazy { Crypto.sha256(png).toHexString() }
    }
}

private fun ByteArray.toHexString() = joinToString("") { "%02x".format(it) }

/**
 * Reads, writes and watches the system clipboard. In the daemon this runs as shell, which
 * Android lets read the clipboard from the background.
 *
 * Images we put on the clipboard stay in memory here; [app.syncboard.ipc.ClipProvider]
 * fetches them over IPC when another app pastes.
 */
class ClipboardBridge(context: Context, private val external: Boolean = false) {
    private val ctx = context.applicationContext
    private val cm = context.getSystemService(Context.CLIPBOARD_SERVICE) as ClipboardManager
    val resolver: android.content.ContentResolver = context.contentResolver
    private val main = Handler(Looper.getMainLooper())
    private val externalQueue = java.util.concurrent.ConcurrentLinkedQueue<Clip>()
    private val externalListeners = java.util.concurrent.CopyOnWriteArrayList<() -> Unit>()
    @Volatile private var lastSetText: String? = null
    private val pendingWrites = ArrayDeque<ClipData>()
    @Volatile private var pendingReceiverRegistered = false
    private val galleryLock = Any()
    private val galleryByContent = LinkedHashMap<String, String>()

    /** LSPosed module saw a new clip; wake the engine. */
    fun inject(clip: Clip) {
        if (clip is Clip.Text && clip.text == lastSetText) return
        externalQueue.add(clip)
        externalListeners.forEach { runCatching { it() } }
    }
    private var lastTimestamp = -1L
    @Volatile private var image: Pair<String, ByteArray>? = null

    fun image(name: String): ByteArray? = image?.takeIf { it.first == name }?.second

    /** [onChange] runs on the main looper; do the reading elsewhere. */
    fun listen(onChange: () -> Unit) {
        if (external) { externalListeners.add(onChange); return }
        main.post { cm.addPrimaryClipChangedListener { onChange() } }
    }

    /** 接收 LSPosed 模块（SystemUI）推来的剪贴板内容。 */
    fun listenRemote(onText: (String) -> Unit) {
        val filter = android.content.IntentFilter(ACTION_CLIP_SYNC)
        val r = object : android.content.BroadcastReceiver() {
            override fun onReceive(c: android.content.Context, i: android.content.Intent) {
                val t = i.getStringExtra("text") ?: return
                if (t.isEmpty()) return
                onText(t)
            }
        }
        if (android.os.Build.VERSION.SDK_INT >= 33) {
            ctx.registerReceiver(r, filter, android.content.Context.RECEIVER_EXPORTED)
        } else {
            @Suppress("UnspecifiedRegisterReceiverFlag")
            ctx.registerReceiver(r, filter)
        }
    }

    /**
     * Returns the current clip if it is new and something we sync. Blocking (images are
     * read through the `content` command), so call it off the main thread.
     */
    fun readIfNew(maxImage: Int): Clip? {
        if (external) return externalQueue.poll()
        val clip = cm.primaryClip ?: return null
        val desc = clip.description
        val ts = desc.timestamp
        synchronized(this) {
            if (ts != 0L && ts == lastTimestamp) return null
            lastTimestamp = ts
        }
        val mimes = (0 until desc.mimeTypeCount).map { desc.getMimeType(it) }
        // Log types and sizes only, never clipboard content.
        Log.d(TAG, "clip changed: $mimes, items=${clip.itemCount}")
        if (desc.extras?.getBoolean(EXTRA_IS_SENSITIVE) == true) {
            Log.d(TAG, "skipped: marked sensitive")
            return null
        }
        if (clip.itemCount == 0) return null
        val item = clip.getItemAt(0)
        item.uri?.let { uri ->
            if (uri.authority == PROVIDER_AUTHORITY || uri == ownUri) return null // our own write
            if (mimes.any { it.startsWith("image/") }) {
                val png = readImage(uri, maxImage) ?: return null
                return Clip.Image(png)
            }
        }
        val text = item.text?.toString() ?: item.htmlText
        if (text.isNullOrEmpty()) {
            Log.d(TAG, "skipped: no text and no image (uri authority=${item.uri?.authority})")
            return null
        }
        return Clip.Text(text)
    }

    fun setText(text: String) {
        lastSetText = text
        postClip(ClipData.newPlainText(LABEL, text))
    }

    @Volatile private var ownUri: Uri? = null

    /**
     * Puts an image that already lives in MediaStore (a screenshot) on the clipboard by its
     * own URI. Pasting then works even when the SyncBoard app isn't running: ROMs such as
     * OriginOS won't start it for other apps, and [setImage]'s URIs need its provider.
     */
    fun setMediaImage(uri: Uri, mime: String) {
        ownUri = uri
        // QQ's paste path is the system-native image preview. Keep the exact ClipData shape
        // produced by copying an image from Gallery; a custom description breaks that overlay.
        val clip = ClipData.newUri(ctx.contentResolver, LABEL, uri)
        postClip(clip)
        grantImageRead(uri)
    }

    /** The MediaStore URI and type of a file under shared storage, if it is indexed yet. */
    fun mediaUriOf(path: String): Pair<Uri, String>? = runCatching {
        val images = android.provider.MediaStore.Images.Media.EXTERNAL_CONTENT_URI
        @Suppress("DEPRECATION")
        val data = android.provider.MediaStore.MediaColumns.DATA
        resolver.query(images, arrayOf(android.provider.BaseColumns._ID, android.provider.MediaStore.MediaColumns.MIME_TYPE),
            "$data=?", arrayOf(path), null)?.use { c ->
            if (c.moveToFirst()) android.content.ContentUris.withAppendedId(images, c.getLong(0)) to (c.getString(1) ?: "image/png") else null
        }
    }.onFailure { Log.w(TAG, "MediaStore lookup failed", it) }.getOrNull()

    /**
     * Puts a received image on the clipboard as a MediaStore item, so any app can paste it.
     *
     * Reuses one slot (`yuclip-clipboard.png`) and deletes older `yuclip-*` rows, so syncing
     * images does not keep growing storage.
     */
    fun setImageRobust(png: ByteArray) {
        val uri = runCatching { writeSlot(png) }
            .onFailure { DaemonLog.w("MediaStore clipboard image failed: ${it.message}") }
            .getOrNull()
        if (uri != null) setMediaImage(uri, "image/jpeg") else setImageMemory(png)
    }

    /**
     * Imports a received screenshot into a normal MediaStore image album. Gallery
     * apps, WeChat and QQ can then discover and share it directly.
     */
    fun importGalleryImage(source: File, displayName: String, album: String, retainDays: Int): String? {
        if (android.os.Build.VERSION.SDK_INT < android.os.Build.VERSION_CODES.Q) return null
        return synchronized(galleryLock) {
            val resolver = ctx.contentResolver
            val collection = android.provider.MediaStore.Images.Media.EXTERNAL_CONTENT_URI
            val safeAlbum = album.filter { it.isLetterOrDigit() || it == '_' || it == '-' }.ifEmpty { ALBUM_NAME }
            val relativePath = "Pictures/$safeAlbum/"
            val contentKey = imageContentKey(source)
            val known = contentKey?.let { galleryByContent[it] }
            if (known != null) {
                val valid = runCatching {
                    resolver.openFileDescriptor(android.net.Uri.parse(known), "r")?.use { }
                }.isSuccess
                if (valid) return@synchronized known
                galleryByContent.values.remove(known)
            }
            val safeName = displayName.substringAfterLast('/').substringAfterLast('\\').ifBlank { "image.png" }
            val mime = when (safeName.substringAfterLast('.', "").lowercase()) {
                "jpg", "jpeg" -> "image/jpeg"
                "webp" -> "image/webp"
                "gif" -> "image/gif"
                else -> "image/png"
            }
            val values = android.content.ContentValues().apply {
                put(android.provider.MediaStore.MediaColumns.DISPLAY_NAME, safeName)
                put(android.provider.MediaStore.MediaColumns.MIME_TYPE, mime)
                put(android.provider.MediaStore.MediaColumns.RELATIVE_PATH, relativePath)
                put(android.provider.MediaStore.MediaColumns.IS_PENDING, 1)
            }
            val uri = resolver.insert(collection, values) ?: return@synchronized null
            try {
                resolver.openOutputStream(uri, "w")?.use { output ->
                    source.inputStream().use { input -> input.copyTo(output) }
                } ?: throw java.io.IOException("cannot open MediaStore output")
                resolver.update(uri, android.content.ContentValues().apply {
                    put(android.provider.MediaStore.MediaColumns.IS_PENDING, 0)
                    put(android.provider.MediaStore.MediaColumns.SIZE, source.length())
                }, null, null)
                cleanupGallery(relativePath, retainDays)
                val uriText = uri.toString()
                if (contentKey != null) {
                    if (galleryByContent.size >= 512) {
                        galleryByContent.remove(galleryByContent.keys.first())
                    }
                    galleryByContent[contentKey] = uriText
                }
                uriText
            } catch (e: Exception) {
                runCatching { resolver.delete(uri, null, null) }
                DaemonLog.w("gallery import failed for $safeName: ${e.message}")
                null
            }
        }
    }

    /** Stable pixel identity, independent of PNG/JPEG encoding or source path. */
    private fun contentKey(bitmap: Bitmap): String {
        val pixels = java.nio.ByteBuffer.allocate(bitmap.byteCount)
        bitmap.copyPixelsToBuffer(pixels)
        val digest = MessageDigest.getInstance("SHA-256")
        digest.update("${bitmap.width}x${bitmap.height}:".toByteArray())
        digest.update(pixels.array())
        return digest.digest().joinToString("") { "%02x".format(it) }
    }

    private fun imageContentKey(source: File): String? = runCatching {
        val bitmap = BitmapFactory.decodeFile(source.path) ?: return@runCatching null
        try {
            contentKey(bitmap)
        } finally {
            bitmap.recycle()
        }
    }.getOrNull()

    /** Removes duplicate pixels left by older two-path imports and seeds dedupe state. */
    fun dedupeGallery(relativePath: String): Int {
        val resolver = ctx.contentResolver
        val collection = android.provider.MediaStore.Images.Media.EXTERNAL_CONTENT_URI
        val seen = HashMap<String, String>()
        var removed = 0
        val duplicateIds = ArrayList<Long>()
        runCatching {
            resolver.query(
                collection,
                arrayOf(android.provider.BaseColumns._ID),
                "${android.provider.MediaStore.MediaColumns.RELATIVE_PATH}=?",
                arrayOf(relativePath),
                "${android.provider.MediaStore.MediaColumns.DATE_ADDED} ASC",
            )?.use { c ->
                while (c.moveToNext()) {
                    val id = c.getLong(0)
                    val uri = android.content.ContentUris.withAppendedId(collection, id)
                    val bitmap = resolver.openInputStream(uri)?.use { BitmapFactory.decodeStream(it) } ?: continue
                    val key = try {
                        contentKey(bitmap)
                    } finally {
                        bitmap.recycle()
                    }
                    if (seen.putIfAbsent(key, uri.toString()) != null) {
                        duplicateIds += id
                    }
                }
            }
        }.onFailure { DaemonLog.w("gallery dedupe scan failed: ${it.message}") }
        for (id in duplicateIds) {
            val uri = android.content.ContentUris.withAppendedId(collection, id)
            if (runCatching { resolver.delete(uri, null, null) }.getOrDefault(0) > 0) removed++
        }
        synchronized(galleryLock) {
            galleryByContent.clear()
            galleryByContent.putAll(seen)
        }
        if (removed > 0) DaemonLog.i("gallery dedupe removed $removed duplicate image(s)")
        return removed
    }

    /** Persists clipboard PNG bytes as a unique image in the one visible YSync album. */
    fun importGalleryPng(png: ByteArray, album: String, retainDays: Int): String? {
        val tempDir = File(ctx.cacheDir, "gallery-clipboard").apply { mkdirs() }
        val temp = File(tempDir, "YSync-${System.currentTimeMillis()}.png")
        return try {
            temp.writeBytes(png)
            importGalleryImage(temp, temp.name, album, retainDays)
        } finally {
            temp.delete()
        }
    }

    /** Removes the legacy clipboard album after its entries were consolidated. */
    fun removeLegacyClipboardAlbum() {
        runCatching {
            ctx.contentResolver.delete(
                android.provider.MediaStore.Images.Media.EXTERNAL_CONTENT_URI,
                "${android.provider.MediaStore.MediaColumns.RELATIVE_PATH}=?",
                arrayOf(EARLIER_ALBUM_PATH),
            )
        }.onFailure { DaemonLog.w("legacy YuClipboard cleanup failed: ${it.message}") }
    }

    /**
     * Moves existing MediaStore entries to the branded album without deleting and reimporting
     * them. Rows that the provider refuses to move stay in the old album and can still be
     * removed by the explicit "clear computer images" action.
     */
    fun migrateGalleryAlbum(from: String, to: String): Int {
        if (from == to) return 0
        val resolver = ctx.contentResolver
        val collection = android.provider.MediaStore.Images.Media.EXTERNAL_CONTENT_URI
        val ids = ArrayList<Long>()
        runCatching {
            resolver.query(
                collection,
                arrayOf(android.provider.BaseColumns._ID),
                "${android.provider.MediaStore.MediaColumns.RELATIVE_PATH}=?",
                arrayOf(from),
                null,
            )?.use { c ->
                while (c.moveToNext()) ids += c.getLong(0)
            }
        }.onFailure { DaemonLog.w("gallery migration scan failed: ${it.message}") }

        var moved = 0
        for (id in ids) {
            val uri = android.content.ContentUris.withAppendedId(collection, id)
            val values = android.content.ContentValues().apply {
                put(android.provider.MediaStore.MediaColumns.RELATIVE_PATH, to)
                put(android.provider.MediaStore.MediaColumns.IS_PENDING, 0)
            }
            val changed = runCatching {
                resolver.update(
                    uri,
                    values,
                    "${android.provider.MediaStore.MediaColumns.RELATIVE_PATH}=?",
                    arrayOf(from),
                )
            }.onFailure {
                DaemonLog.w("gallery migration failed for $uri: ${it.message}")
            }.getOrDefault(0)
            if (changed > 0) moved++
        }
        if (moved > 0) DaemonLog.i("gallery migrated $moved image(s): $from -> $to")
        return moved
    }

    fun cleanupGallery(relativePath: String, retainDays: Int) {
        if (retainDays <= 0) return
        val cutoff = System.currentTimeMillis() / 1000 - retainDays.toLong() * 24 * 3600
        runCatching {
            ctx.contentResolver.delete(
                android.provider.MediaStore.Images.Media.EXTERNAL_CONTENT_URI,
                "${android.provider.MediaStore.MediaColumns.RELATIVE_PATH}=? AND ${android.provider.MediaStore.MediaColumns.DATE_ADDED}<?",
                arrayOf(relativePath, cutoff.toString()),
            )
        }.onFailure { DaemonLog.w("gallery cleanup failed: ${it.message}") }
    }

    /** Deletes every image in one YSync-owned album and returns bytes removed. */
    fun purgeGallery(relativePath: String): Long {
        val resolver = ctx.contentResolver
        val collection = android.provider.MediaStore.Images.Media.EXTERNAL_CONTENT_URI
        val selection = "${android.provider.MediaStore.MediaColumns.RELATIVE_PATH}=?"
        val args = arrayOf(relativePath)
        val bytes = runCatching {
            var total = 0L
            resolver.query(
                collection,
                arrayOf(android.provider.MediaStore.MediaColumns.SIZE),
                selection,
                args,
                null,
            )?.use { c ->
                while (c.moveToNext()) total += c.getLong(0).coerceAtLeast(0)
            }
            total
        }.getOrDefault(0L)
        val deleted = runCatching { resolver.delete(collection, selection, args) }.getOrDefault(0)
        if (deleted > 0) DaemonLog.i("gallery purged: $deleted image(s), $bytes bytes")
        return bytes
    }

    private fun writeSlot(png: ByteArray): Uri? {
        val resolver = ctx.contentResolver
        val jpeg = toJpeg(png) ?: return null
        val collection = android.provider.MediaStore.Images.Media.EXTERNAL_CONTENT_URI
        val idCol = arrayOf(android.provider.BaseColumns._ID)
        val nameSel = "${android.provider.MediaStore.MediaColumns.DISPLAY_NAME}=?"
        val dirSel = "${android.provider.MediaStore.MediaColumns.RELATIVE_PATH}=?"
        // A normal Images collection URI is what WeChat/QQ accept on HyperOS.
        val dir = ALBUM_PATH
        val existing = resolver.query(collection, idCol, "$nameSel AND $dirSel", arrayOf(SLOT_NAME, dir), null)
            ?.use { if (it.moveToFirst()) it.getLong(0) else null }
        val pending = android.content.ContentValues().apply {
            put(android.provider.MediaStore.MediaColumns.IS_PENDING, 1)
        }
        val target = if (existing != null) {
            android.content.ContentUris.withAppendedId(collection, existing)
        } else {
            resolver.insert(collection, android.content.ContentValues().apply {
                put(android.provider.MediaStore.MediaColumns.DISPLAY_NAME, SLOT_NAME)
                put(android.provider.MediaStore.MediaColumns.MIME_TYPE, "image/jpeg")
                put(android.provider.MediaStore.MediaColumns.RELATIVE_PATH, dir)
                put(android.provider.MediaStore.MediaColumns.IS_PENDING, 1)
            }) ?: return null
        }
        resolver.update(target, pending, null, null)
        resolver.openOutputStream(target, "wt")?.use { it.write(jpeg) } ?: return null
        resolver.update(target, android.content.ContentValues().apply {
            put(android.provider.MediaStore.MediaColumns.IS_PENDING, 0)
            put(android.provider.MediaStore.MediaColumns.SIZE, jpeg.size)
        }, null, null)
        // Drop files written by earlier versions (one per paste).
        runCatching {
            resolver.delete(collection, "${android.provider.MediaStore.MediaColumns.DISPLAY_NAME} LIKE ? AND ${android.provider.BaseColumns._ID}<>?",
                arrayOf("yuclip-%", target.lastPathSegment ?: ""))
        }
        return target
    }

    /**
     * Writes [png] into the private cache and returns the content:// URI the module should put
     * on the clipboard. Keeping it on disk is what lets QQ/WeChat read it after the write.
     */
    fun stageImage(png: ByteArray): String {
        val dir = java.io.File(ctx.filesDir, "clip").apply { mkdirs() }
        val name = "clip-${Crypto.randomId()}.png"
        dir.listFiles()?.forEach { it.delete() }
        val f = java.io.File(dir, name)
        f.writeBytes(png)
        image = name to png
        return "content://$PROVIDER_AUTHORITY/$name"
    }

    fun setImage(png: ByteArray) {
        setImageRobust(png)
    }

    private fun setImageMemory(png: ByteArray) {
        val name = "clip-${Crypto.randomId()}.png"
        image = name to png
        val uri = Uri.parse("content://$PROVIDER_AUTHORITY/$name")
        val clip = ClipData(ClipDescription(LABEL, arrayOf("image/png", "image/*")), ClipData.Item(uri))
        postClip(clip)
    }

    private fun grantImageRead(uri: Uri) {
        for (pkg in GRANT_PACKAGES) {
            runCatching { ctx.grantUriPermission(pkg, uri, Intent.FLAG_GRANT_READ_URI_PERMISSION) }
        }
    }

    private fun toJpeg(png: ByteArray): ByteArray? = runCatching {
        val bitmap = BitmapFactory.decodeByteArray(png, 0, png.size) ?: return@runCatching null
        ByteArrayOutputStream().use { out ->
            bitmap.compress(Bitmap.CompressFormat.JPEG, 95, out)
            bitmap.recycle()
            out.toByteArray()
        }
    }.getOrNull()

    /**
     * HyperOS silently drops clipboard writes while locked/asleep, including system uid.
     * Queue every write in order and replay only after the device is interactive and unlocked.
     */
    private fun postClip(clip: ClipData) {
        main.post {
            if (!canWriteNow()) {
                synchronized(pendingWrites) {
                    pendingWrites.addLast(clip)
                    while (pendingWrites.size > 32) pendingWrites.removeFirst()
                }
                ensurePendingReceiver()
                Log.i(TAG, "clipboard write deferred until unlock")
                return@post
            }
            writeNow(clip, 0)
        }
    }

    private fun writeNow(clip: ClipData, attempt: Int) {
        if (!canWriteNow()) {
            synchronized(pendingWrites) { pendingWrites.addFirst(clip) }
            ensurePendingReceiver()
            return
        }
        runCatching { cm.setPrimaryClip(clip) }
            .onFailure { Log.w(TAG, "clipboard write threw", it) }
        val item = cm.primaryClip?.takeIf { it.itemCount > 0 }?.getItemAt(0)
        val expectedText = clip.takeIf { it.itemCount > 0 }?.getItemAt(0)?.text?.toString()
        val expectedUri = clip.takeIf { it.itemCount > 0 }?.getItemAt(0)?.uri
        val applied = when {
            expectedText != null -> item?.text?.toString() == expectedText
            expectedUri != null -> item?.uri == expectedUri
            else -> true
        }
        if (!applied && attempt < 1) {
            Log.w(TAG, "clipboard write not applied, retrying once")
            main.postDelayed({ writeNow(clip, attempt + 1) }, 600)
        } else if (!applied) {
            Log.w(TAG, "clipboard write still not applied after retry")
        }
    }

    private fun canWriteNow(): Boolean {
        val km = ctx.getSystemService(Context.KEYGUARD_SERVICE) as? KeyguardManager
        val pm = ctx.getSystemService(Context.POWER_SERVICE) as? PowerManager
        return km?.isKeyguardLocked != true && pm?.isInteractive != false
    }

    private fun ensurePendingReceiver() {
        if (pendingReceiverRegistered) return
        synchronized(this) {
            if (pendingReceiverRegistered) return
            val r = object : android.content.BroadcastReceiver() {
                override fun onReceive(context: Context, intent: Intent) {
                    main.postDelayed({ drainPending() }, 500)
                }
            }
            val filter = android.content.IntentFilter().apply {
                addAction(Intent.ACTION_USER_PRESENT)
                addAction(Intent.ACTION_SCREEN_ON)
            }
            if (android.os.Build.VERSION.SDK_INT >= 33) {
                ctx.registerReceiver(r, filter, Context.RECEIVER_EXPORTED)
            } else {
                @Suppress("UnspecifiedRegisterReceiverFlag")
                ctx.registerReceiver(r, filter)
            }
            pendingReceiverRegistered = true
        }
    }

    private fun drainPending() {
        if (!canWriteNow()) return
        while (true) {
            val next = synchronized(pendingWrites) {
                if (pendingWrites.isEmpty()) null else pendingWrites.removeFirst()
            } ?: return
            writeNow(next, 0)
        }
    }

    /** `content read` runs as shell, which the clipboard granted access to the URI. */
    private fun readImage(uri: Uri, max: Int): ByteArray? {
        return try {
            // SystemUI runs with system uid and clipboard grants it direct provider access.
            // The shell helper below remains the fallback for foreground/service processes.
            val direct = runCatching {
                resolver.openInputStream(uri)?.use { input ->
                    val out = ByteArrayOutputStream()
                    val buf = ByteArray(64 * 1024)
                    while (true) {
                        val n = input.read(buf)
                        if (n < 0) break
                        out.write(buf, 0, n)
                        if (out.size() > MAX_RAW_IMAGE) return@use null
                    }
                    out.toByteArray()
                }
            }.getOrNull()
            if (direct != null && direct.isNotEmpty()) {
                Log.d(TAG, "read ${direct.size} bytes from ${uri.authority} directly")
                return toPng(direct, max)
            }
            val p = ProcessBuilder("content", "read", "--uri", uri.toString()).start()
            val bytes = p.inputStream.use { input ->
                val out = ByteArrayOutputStream()
                val buf = ByteArray(64 * 1024)
                while (true) {
                    val n = input.read(buf)
                    if (n < 0) break
                    out.write(buf, 0, n)
                    if (out.size() > MAX_RAW_IMAGE) return@use null
                }
                out.toByteArray()
            }
            val err = p.errorStream.bufferedReader().readText().trim()
            val code = p.waitFor()
            when {
                bytes == null -> { Log.w(TAG, "image from ${uri.authority} is over ${MAX_RAW_IMAGE / 1048576} MB, skipped"); null }
                bytes.isEmpty() -> { Log.w(TAG, "content read ${uri.authority} failed (exit $code): ${err.take(200)}"); null }
                else -> { Log.d(TAG, "read ${bytes.size} bytes from ${uri.authority}"); toPng(bytes, max) }
            }
        } catch (e: Exception) {
            Log.w(TAG, "reading image from ${uri.authority} failed", e)
            null
        }
    }

    companion object {
        const val LABEL = "YSync"
        const val ALBUM_NAME = "YSync"
        const val ALBUM_PATH = "Pictures/YSync/"
        const val LEGACY_ALBUM_PATH = "Pictures/SyncBoard/"
        const val EARLIER_ALBUM_PATH = "Pictures/YuClipboard/"
        const val SLOT_NAME = "ysync-clipboard.jpg"
        const val PROVIDER_AUTHORITY = "app.syncboard.clip"
        private const val ACTION_CLIP_SYNC = "app.syncboard.CLIP_SYNC"
        private const val EXTRA_IS_SENSITIVE = "android.content.extra.IS_SENSITIVE"
        private const val TAG = "SyncBoard"
        private val GRANT_PACKAGES = listOf("com.tencent.mm", "com.tencent.mobileqq")
        private val PNG_MAGIC = byteArrayOf(0x89.toByte(), 0x50, 0x4E, 0x47)

        /** Largest encoded image we accept before decoding (photos can be big JPEGs). */
        const val MAX_RAW_IMAGE = 64 * 1024 * 1024

        /** Longest side after decoding; keeps a 50 MP photo from taking ~200 MB as a bitmap. */
        private const val MAX_SIDE = 4096

        /** Re-encodes to PNG (downscaling if needed) so the PC always gets PNG ≤ [max]. */
        fun toPng(bytes: ByteArray, max: Int): ByteArray? {
            if (bytes.size <= max && bytes.size > 4 && bytes.copyOf(4).contentEquals(PNG_MAGIC)) return bytes
            return try {
                val bounds = BitmapFactory.Options().apply { inJustDecodeBounds = true }
                BitmapFactory.decodeByteArray(bytes, 0, bytes.size, bounds)
                if (bounds.outWidth <= 0 || bounds.outHeight <= 0) {
                    Log.w(TAG, "not a decodable image (${bytes.size} bytes, type ${bounds.outMimeType})")
                    return null
                }
                var sample = 1
                while (maxOf(bounds.outWidth, bounds.outHeight) / sample > MAX_SIDE) sample *= 2
                var bmp: Bitmap = BitmapFactory.decodeByteArray(bytes, 0, bytes.size,
                    BitmapFactory.Options().apply { inSampleSize = sample }) ?: run {
                    Log.w(TAG, "decode failed (${bounds.outWidth}x${bounds.outHeight} ${bounds.outMimeType})")
                    return null
                }
                repeat(4) {
                    val out = ByteArrayOutputStream()
                    bmp.compress(Bitmap.CompressFormat.PNG, 100, out)
                    if (out.size() <= max) {
                        Log.d(TAG, "png ${bmp.width}x${bmp.height}, ${out.size()} bytes (from ${bounds.outMimeType})")
                        return out.toByteArray()
                    }
                    bmp = Bitmap.createScaledBitmap(bmp, bmp.width * 7 / 10, bmp.height * 7 / 10, true)
                }
                Log.w(TAG, "image still over ${max / 1048576} MB after downscaling, skipped")
                null
            } catch (e: OutOfMemoryError) {
                Log.w(TAG, "out of memory converting a ${bytes.size}-byte image", e)
                null
            }
        }
    }
}
