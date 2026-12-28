package org.unisync.android.clipboard

import android.content.Context
import android.net.Uri
import android.provider.OpenableColumns
import org.unisync.android.nativebridge.FileTransfer
import org.unisync.android.nativebridge.UniSyncBridge
import java.io.File
import java.util.UUID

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

    private data class Owners(val peersByTransfer: MutableMap<String, String>, val waitForIdle: Boolean)

    // A null entry protects the directory while copying or offering files to more peers.
    private val pending = mutableMapOf<File, Owners?>()

    fun rootDir(context: Context): File = File(context.cacheDir, ROOT_DIR)

    @Synchronized
    fun hasActiveStaging(): Boolean = pending.isNotEmpty()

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
        val stageDir = newStageDir(context)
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
            if (staged.isEmpty()) bindOrDiscard(stageDir, emptyMap())
            return StagedSendResult(stageDir, staged, failed)
        } catch (t: Throwable) {
            bindOrDiscard(stageDir, emptyMap())
            throw t
        }
    }

    /** Writes each of [texts] to a text file of its own in a new stage directory. */
    fun stageTexts(context: Context, texts: List<String>): StagedSendResult {
        val stageDir = newStageDir(context)
        try {
            val staged = texts.map { text ->
                uniqueTargetFile(stageDir, "Shared text.txt").apply { writeText(text) }.absolutePath
            }
            return StagedSendResult(stageDir, staged, failedCount = 0)
        } catch (t: Throwable) {
            bindOrDiscard(stageDir, emptyMap())
            throw t
        }
    }

    private fun newStageDir(context: Context): File {
        val stageDir = File(rootDir(context), UUID.randomUUID().toString())
        synchronized(this) {
            check(stageDir.mkdirs()) { "Couldn't create transfer directory" }
            pending[stageDir] = null
        }
        return stageDir
    }

    /** Publish all owners atomically. A single failed offer cannot discard another peer's files. */
    @Synchronized
    fun bindOrDiscard(stageDir: File, peersByTransfer: Map<String, String>, waitForIdle: Boolean = false) {
        if (peersByTransfer.isNotEmpty() || waitForIdle) {
            pending[stageDir] = Owners(peersByTransfer.toMutableMap(), waitForIdle)
        } else {
            pending.remove(stageDir)
            stageDir.deleteRecursively()
        }
    }

    /** Serialize reads with binding so a stale idle snapshot cannot sweep a newer send. */
    @Synchronized
    fun refreshTransfers(context: Context): List<FileTransfer>? {
        val transfers = runCatching { UniSyncBridge.listTransfers() }.getOrNull() ?: return null
        cleanupCompletedTransfers(context, transfers) {
            runCatching { UniSyncBridge.getStatus()?.peers?.map { it.deviceId }?.toSet() }.getOrNull()
        }
        return transfers
    }

    @Synchronized
    internal fun cleanupCompletedTransfers(
        context: Context,
        transfers: List<FileTransfer>,
        pairedIds: () -> Set<String>? = { null }
    ) {
        val byId = transfers.associateBy { it.transferId }
        val paired by lazy(pairedIds)
        val idle = transfers.none {
            it.direction == "outgoing" && (it.status !in TERMINAL_STATUSES || it.needsSources)
        }
        val entries = pending.iterator()
        while (entries.hasNext()) {
            val (dir, owners) = entries.next()
            if (owners == null) continue
            owners.peersByTransfer.entries.removeAll { (id, peer) ->
                val transfer = byId[id]
                // A missing transfer alone is not proof of completion. Revocation removes
                // its native receipt, so check current Circle membership before cleanup.
                if (transfer == null) paired?.contains(peer) == false
                else transfer.status in TERMINAL_STATUSES && !transfer.needsSources
            }
            if (owners.peersByTransfer.isEmpty() && (idle || !owners.waitForIdle)) {
                entries.remove()
                dir.deleteRecursively()
            }
        }

        // A service restart may resume an outgoing transfer from a previous process.
        if (idle) {
            rootDir(context).listFiles()?.forEach { dir ->
                if (dir !in pending) dir.deleteRecursively()
            }
        }
    }
}
