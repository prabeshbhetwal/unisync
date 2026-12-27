package org.unisync.android.clipboard

import android.content.ContentValues
import android.content.Context
import android.net.Uri
import android.os.Build
import android.os.Environment
import android.provider.MediaStore
import android.provider.OpenableColumns
import androidx.annotation.RequiresApi
import org.unisync.android.nativebridge.FileTransfer
import java.io.File

/**
 * Moves files that arrived in a transfer from app-private storage to Downloads/UniSync, and
 * remembers which finished transfers have been dealt with.
 */
internal object ReceivedFiles {
    private const val PREFS = "unisync_received_files"
    private const val KEY_SETTLED = "settled"
    private const val MOVED = "moved:"

    private fun prefs(context: Context) = context.getSharedPreferences(PREFS, Context.MODE_PRIVATE)

    private fun movedKey(transferId: String, path: String) = "$MOVED$transferId:$path"

    private fun settledKey(transfer: FileTransfer) = "${transfer.transferId}:${transfer.status}"

    /**
     * The path or content URI of a file received in [transferId], for [receivedAttachment]. The engine
     * keeps reporting its original [path].
     */
    fun locate(context: Context, transferId: String, path: String): String =
        prefs(context).getString(movedKey(transferId, path), null) ?: path

    /** Incoming transfers that completed or failed and have not been settled yet. */
    @Synchronized
    fun unsettled(context: Context, transfers: List<FileTransfer>): List<FileTransfer> {
        val prefs = prefs(context)
        val ended = transfers.filter {
            it.direction == "incoming" && (it.status == "completed" || it.status == "failed")
        }
        val known = prefs.getStringSet(KEY_SETTLED, null)
        if (known == null) {
            // First run of this feature: transfers from before it are old news.
            prefs.edit().putStringSet(KEY_SETTLED, ended.mapTo(HashSet(), ::settledKey)).apply()
            return emptyList()
        }
        val ids = transfers.mapTo(HashSet()) { it.transferId }
        val gone = prefs.all.keys.filter { it.startsWith(MOVED) && it.removePrefix(MOVED).substringBefore(':') !in ids }
        val kept = known.filterTo(HashSet()) { it.substringBefore(':') in ids }
        if (gone.isNotEmpty() || kept.size != known.size) {
            prefs.edit().apply { gone.forEach(::remove) }.putStringSet(KEY_SETTLED, kept).apply()
        }
        return ended.filter { settledKey(it) !in kept }
    }

    @Synchronized
    fun settle(context: Context, transfer: FileTransfer) {
        val prefs = prefs(context)
        val known = prefs.getStringSet(KEY_SETTLED, null).orEmpty()
        prefs.edit().putStringSet(KEY_SETTLED, known + settledKey(transfer)).apply()
    }

    /**
     * Puts every file of a completed [transfer] in Downloads/UniSync. Returns false when any of them
     * had to stay inside UniSync; those stay available in the app.
     */
    fun moveToDownloads(
        context: Context,
        transfer: FileTransfer,
        save: (File, String) -> String? = { file, folder ->
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) saveToDownloads(context, file, folder) else null
        }
    ): Boolean {
        val root = receivedFilesDirectory(context).canonicalFile
        return transfer.savedPaths.map { path ->
            val key = movedKey(transfer.transferId, path)
            if (prefs(context).contains(key)) return@map true
            val file = File(path).canonicalFile
            if (!file.isFile || !file.toPath().startsWith(root.toPath())) return@map false
            val folder = file.parentFile?.relativeTo(root)?.path.orEmpty()
            val saved = runCatching { save(file, folder) }.getOrNull() ?: return@map false
            // Record the new place before removing the original, so the file is always reachable.
            val recorded = prefs(context).edit().putString(key, saved).commit()
            if (recorded) file.delete()
            recorded
        }.all { it }
    }

    /**
     * Copies [source] through MediaStore and returns the copy's content URI, or null when the copy is
     * incomplete. The copy is only read through that URI: Android 10 can refuse its file path.
     */
    @RequiresApi(Build.VERSION_CODES.Q)
    private fun saveToDownloads(context: Context, source: File, folder: String): String? {
        val resolver = context.contentResolver
        val collection = MediaStore.Downloads.getContentUri(MediaStore.VOLUME_EXTERNAL_PRIMARY)
        val values = ContentValues().apply {
            put(MediaStore.Downloads.DISPLAY_NAME, source.name)
            put(MediaStore.Downloads.MIME_TYPE, mimeForName(source.name))
            put(
                MediaStore.Downloads.RELATIVE_PATH,
                listOf(Environment.DIRECTORY_DOWNLOADS, "UniSync", folder).filter(String::isNotEmpty).joinToString("/")
            )
            put(MediaStore.Downloads.IS_PENDING, 1)
        }
        val uri = checkNotNull(resolver.insert(collection, values))
        val saved = runCatching {
            checkNotNull(resolver.openOutputStream(uri, "w")).use { output ->
                source.inputStream().use { it.copyTo(output, 256 * 1024) }
            }
            resolver.update(uri, ContentValues().apply { put(MediaStore.Downloads.IS_PENDING, 0) }, null, null)
            uri.takeIf { publishedSize(context, it) == source.length() }
        }.getOrNull()
        if (saved == null) runCatching { resolver.delete(uri, null, null) }
        return saved?.toString()
    }
}

internal const val CONTENT_PREFIX = "content://"

/** Opens the file, so a missing or unreadable one throws. */
private fun publishedSize(context: Context, uri: Uri): Long =
    checkNotNull(context.contentResolver.openFileDescriptor(uri, "r")).use { it.statSize }

/** A file UniSync put in Downloads. Throws when it has been deleted since. */
internal fun publishedAttachment(context: Context, uri: Uri): LocalAttachment {
    publishedSize(context, uri)
    val name = context.contentResolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME), null, null, null)
        ?.use { if (it.moveToFirst()) it.getString(0) else null } ?: "file"
    return LocalAttachment(File(name), mimeForName(name), uri)
}
