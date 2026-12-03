package app.syncboard.ipc

import android.content.ContentProvider
import android.content.ContentValues
import android.database.Cursor
import android.database.MatrixCursor
import android.net.Uri
import android.os.ParcelFileDescriptor
import android.provider.OpenableColumns
import java.io.File
import java.io.FileNotFoundException

/**
 * Serves the image the engine last put on the clipboard.
 *
 * The engine runs in SystemUI and keeps the PNG in memory. When a pasting app opens this URI,
 * this short-lived provider process fetches the bytes over the existing authenticated IPC
 * channel and serves them from a private cache. The app does not need to stay in the background.
 */
class ClipProvider : ContentProvider() {
    private fun dir() = File(requireNotNull(context).cacheDir, "clip")

    private fun fileFor(uri: Uri): File {
        val name = uri.lastPathSegment ?: throw FileNotFoundException()
        if (!name.matches(Regex("clip-[0-9a-f]+\\.png"))) throw FileNotFoundException(name)
        val f = File(dir(), name)
        if (!f.isFile) {
            dir().listFiles()?.forEach { it.delete() }
            if (!DaemonClient.fetchClip(name, f)) throw FileNotFoundException(name)
        }
        return f
    }

    override fun onCreate() = true

    override fun getType(uri: Uri) = "image/png"

    override fun openFile(uri: Uri, mode: String): ParcelFileDescriptor {
        if (mode != "r") throw SecurityException("read-only")
        return ParcelFileDescriptor.open(fileFor(uri), ParcelFileDescriptor.MODE_READ_ONLY)
    }

    override fun query(
        uri: Uri,
        projection: Array<out String>?,
        selection: String?,
        args: Array<out String>?,
        sort: String?,
    ): Cursor {
        val f = fileFor(uri)
        return MatrixCursor(arrayOf(OpenableColumns.DISPLAY_NAME, OpenableColumns.SIZE)).apply {
            addRow(arrayOf<Any>(f.name, f.length()))
        }
    }

    override fun insert(uri: Uri, values: ContentValues?): Uri? = null
    override fun delete(uri: Uri, selection: String?, args: Array<out String>?) = 0
    override fun update(uri: Uri, values: ContentValues?, selection: String?, args: Array<out String>?) = 0
}
