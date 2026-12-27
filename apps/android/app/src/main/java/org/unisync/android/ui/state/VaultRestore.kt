package org.unisync.android.ui.state

import android.content.ContentResolver
import android.content.Context
import android.net.Uri
import android.widget.Toast
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.asExecutor
import org.json.JSONObject
import org.unisync.android.nativebridge.UniSyncBridge
import java.io.DataInputStream
import java.io.File
import java.nio.file.Files
import java.nio.file.StandardOpenOption

/**
 * Backup and restore work that outlives the screen it was started from. The screen shows
 * [progress] and the result; if it was left, the result is shown as a message instead.
 */
internal object VaultWork {
    val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
    var visible = false
    var progress by mutableStateOf<String?>(null)
    var error by mutableStateOf<String?>(null)
    var success by mutableStateOf<String?>(null)

    fun leave() {
        visible = false
        if (progress == null) {
            error = null
            success = null
        }
    }

    fun announceIfLeft(context: Context) {
        val message = error ?: success ?: return
        if (visible) return
        Toast.makeText(context, message, Toast.LENGTH_LONG).show()
        leave()
    }
}

private val VAULT_HEADER = "UNISYNC1".encodeToByteArray()

/** True for a clip backup made with Export, false for a device migration archive. */
internal fun isVaultBackup(context: Context, uri: Uri): Boolean {
    val header = ByteArray(VAULT_HEADER.size)
    DataInputStream(checkNotNull(context.contentResolver.openInputStream(uri))).use { input ->
        var read = 0
        while (read < header.size) {
            val count = input.read(header, read, header.size - read)
            if (count < 0) return false
            read += count
        }
    }
    return header.contentEquals(VAULT_HEADER)
}

/** Merges a staged backup into the open vault: how many clips were added or updated, and what was left out. */
internal fun mergeVaultBackup(source: VaultImport, passphrase: String): VaultRestored {
    val args = JSONObject().put("id", source.id).put("passphrase", passphrase).put("confirmMerge", true)
    val result = UniSyncBridge.workspace("backup.restore", args)
    if (result.optBoolean("mergeInterrupted")) {
        throw BackupNotice("Merge interrupted. Some clips may have been restored.")
    }
    return VaultRestored(result.getInt("imported"), skippedNote(result))
}

internal fun restoredMessage(count: Int): String = when (count) {
    0 -> "No clips needed to be added or updated."
    1 -> "Restored 1 clip."
    else -> "Restored $count clips."
}

internal data class VaultImport(val id: String, val file: File, val bytes: Long)
internal class BackupNotice(val text: String) : Exception()


internal fun File.discardStagedBackup() {
    Dispatchers.IO.asExecutor().execute { runCatching { delete() } }
}

internal const val BACKUP_LIMIT = "This backup exceeds the 64 MiB mobile limit. Use UniSync desktop."

internal fun pickerResolver(context: Context, uri: Uri): ContentResolver {
    require(uri.scheme == ContentResolver.SCHEME_CONTENT && !uri.authority.isNullOrEmpty())
    require(uri.authority?.substringAfterLast('@') != "${context.packageName}.fileprovider")
    return context.contentResolver
}

// Don't use a document provider's filename, path or reported size. Pin a bounded
// encrypted copy so the provider cannot switch files after the merge prompt.
internal fun stageBackup(context: Context, uri: Uri): VaultImport {
    val resolver = pickerResolver(context, uri)
    val stage = UniSyncBridge.workspace("backup.prepare")
    val file = File(stage.getString("path"))
    val limit = stage.getLong("maxBytes")
    var created = false
    try {
        var bytes = 0L
        DataInputStream(checkNotNull(resolver.openInputStream(uri))).use { input ->
            val header = ByteArray(8)
            input.readFully(header)
            require(header.contentEquals(VAULT_HEADER))
            Files.newOutputStream(file.toPath(), StandardOpenOption.CREATE_NEW, StandardOpenOption.WRITE).use { output ->
                created = true
                output.write(header)
                bytes = header.size.toLong()
                val buffer = ByteArray(64 * 1024)
                while (true) {
                    val count = input.read(buffer)
                    if (count < 0) break
                    require(count > 0)
                    bytes += count
                    if (bytes > limit) throw BackupNotice(BACKUP_LIMIT)
                    output.write(buffer, 0, count)
                }
            }
        }
        require(bytes >= 64)
        return VaultImport(stage.getString("id"), file, bytes)
    } catch (failure: Exception) {
        if (created) file.delete()
        throw failure
    }
}
