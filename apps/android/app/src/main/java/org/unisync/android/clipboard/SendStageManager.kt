package org.unisync.android.clipboard

import android.content.Context
import android.net.Uri
import android.provider.OpenableColumns
import org.unisync.android.nativebridge.FileTransfer
import java.io.File
import java.util.UUID
import java.util.concurrent.ConcurrentHashMap

internal data class StagedSendResult(
    val stageDir: File,
    val stagedPaths: List<String>,
    val failedCount: Int
)

/**
 * Manages isolated per-send staging directories under `cacheDir/send-stage/<uuid>/` with
 * deduplicated filenames and automatic cleanup once transfers finish, fail, or cancel.
 */
internal object SendStageManager {
    private const val ROOT_DIR = "send-stage"
    private val TERMINAL_STATUSES = setOf("completed", "failed", "cancelled", "declined")

    private val activeStagingDirs = ConcurrentHashMap.newKeySet<String>()
    private val transferStageDirs = ConcurrentHashMap<String, File>()

    fun rootDir(context: Context): File = File(context.cacheDir, ROOT_DIR)

    fun hasActiveStaging(): Boolean =
        activeStagingDirs.isNotEmpty() || transferStageDirs.isNotEmpty()

    fun sanitizeFileName(raw: String?, fallbackPrefix: String = "unisync"): String {
        val cleaned = raw
            ?.map { if (it in "/\\:\u0000" || it.isISOControl()) '_' else it }
            ?.joinToString("")
            ?.trim()
            ?.takeUnless { it.isEmpty() || it == "." || it == ".." }
        return cleaned ?: "$fallbackPrefix-${System.currentTimeMillis()}.bin"
    }

    internal fun uniqueTargetFile(dir: File, desiredName: String): File {
        var candidate = File(dir, desiredName)
        var suffix = 2
        while (candidate.exists()) {
            val ext = File(desiredName).extension
            val base = if (ext.isEmpty()) desiredName else desiredName.removeSuffix(".$ext")
            val next = if (ext.isEmpty()) "$base ($suffix)" else "$base ($suffix).$ext"
            candidate = File(dir, next)
            suffix++
        }
        return candidate
    }

    private fun resolveUriFileName(context: Context, uri: Uri): String {
        val queried = runCatching {
            context.contentResolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME), null, null, null)?.use { c ->
                if (c.moveToFirst()) {
                    val idx = c.getColumnIndex(OpenableColumns.DISPLAY_NAME)
                    if (idx >= 0) c.getString(idx) else null
                } else null
            }
        }.getOrNull()
        return sanitizeFileName(queried)
    }

    /**
     * Copies every readable URI into a unique `cacheDir/send-stage/<uuid>/` directory with
     * collision-safe deduplicated filenames. Tracks any unreadable URIs in [StagedSendResult.failedCount].
     */
    fun stageUris(context: Context, uris: List<Uri>): StagedSendResult {
        val stageDir = File(rootDir(context), UUID.randomUUID().toString()).apply { mkdirs() }
        val key = stageDir.absolutePath
        activeStagingDirs.add(key)
        val staged = mutableListOf<String>()
        var failed = 0
        try {
            for (uri in uris) {
                val ok = runCatching {
                    val desired = resolveUriFileName(context, uri)
                    val out = uniqueTargetFile(stageDir, desired)
                    val input = context.contentResolver.openInputStream(uri) ?: return@runCatching false
                    input.use { stream ->
                        out.outputStream().use { output ->
                            stream.copyTo(output, bufferSize = 256 * 1024)
                        }
                    }
                    if (out.isFile) {
                        staged.add(out.absolutePath)
                        true
                    } else {
                        false
                    }
                }.getOrDefault(false)
                if (!ok) failed++
            }
            if (staged.isEmpty()) {
                stageDir.deleteRecursively()
                activeStagingDirs.remove(key)
            }
            return StagedSendResult(stageDir, staged, failed)
        } catch (t: Throwable) {
            stageDir.deleteRecursively()
            activeStagingDirs.remove(key)
            throw t
        }
    }

    /** Binds a staged directory to a started transfer (or deletes it immediately if send failed). */
    fun bindOrDiscard(stageDir: File, transferId: String?) {
        activeStagingDirs.remove(stageDir.absolutePath)
        if (transferId.isNullOrBlank()) {
            stageDir.deleteRecursively()
        } else {
            transferStageDirs[transferId] = stageDir
        }
    }

    /** Removes stage directories for transfers that finished, failed, cancelled, or disappeared. */
    fun cleanupCompletedTransfers(context: Context, transfers: List<FileTransfer>) {
        val byId = transfers.associateBy { it.transferId }
        val toRemove = mutableListOf<String>()
        for ((id, dir) in transferStageDirs) {
            val t = byId[id]
            if (t == null || t.status in TERMINAL_STATUSES) {
                dir.deleteRecursively()
                toRemove.add(id)
            }
        }
        toRemove.forEach { transferStageDirs.remove(it) }

        val anyActiveOutgoing = transfers.any {
            it.direction == "outgoing" && (it.status == "offered" || it.status == "transferring")
        }
        if (!anyActiveOutgoing) {
            sweepOrphans(context)
        }
    }

    /** Sweeps stale directories under `send-stage` left from previous app runs on service startup. */
    fun cleanupOrphanedOnStartup(context: Context) {
        transferStageDirs.clear()
        sweepOrphans(context)
    }

    private fun sweepOrphans(context: Context) {
        val root = rootDir(context)
        if (!root.isDirectory) return
        val protectedPaths = activeStagingDirs.toSet() + transferStageDirs.values.map { it.absolutePath }.toSet()
        root.listFiles()?.forEach { child ->
            if (child.absolutePath !in protectedPaths) {
                runCatching { child.deleteRecursively() }
            }
        }
    }
}
