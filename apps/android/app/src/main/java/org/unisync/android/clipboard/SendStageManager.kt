package org.unisync.android.clipboard

import android.content.Context
import android.net.Uri
import android.os.SystemClock
import android.provider.OpenableColumns
import kotlinx.coroutines.CancellationException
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

    private data class Owners(
        val peersByTransfer: MutableMap<String, String>,
        val waitForIdle: Boolean,
        val attempts: MutableSet<String>,
        val unpairedSince: MutableMap<String, Long> = mutableMapOf(),
        val recoveryDeadline: Long = SystemClock.elapsedRealtime() + 300_000L
    )

    // A null entry protects the directory while copying or offering files to more peers.
    private val pending = mutableMapOf<File, Owners?>()
    // A transfer can finish and be cleared while its batch is still offering to another device.
    private val clearedWhileOffering = mutableSetOf<String>()

    fun rootDir(context: Context): File = File(context.cacheDir, ROOT_DIR)

    @Synchronized
    fun hasActiveStaging(): Boolean = pending.isNotEmpty()

    @Synchronized
    fun isPreparingSend(): Boolean = pending.values.any { it == null }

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
    fun stageUris(context: Context, uris: List<Uri>, checkActive: () -> Unit = {}): StagedSendResult {
        val stageDir = newStageDir(context)
        val staged = mutableListOf<String>()
        var failed = 0
        try {
            val buffer = ByteArray(256 * 1024)
            for (uri in uris) {
                checkActive()
                val ok = try {
                    val desired = resolveUriFileName(context, uri)
                    val out = uniqueTargetFile(stageDir, desired)
                    val input = checkNotNull(context.contentResolver.openInputStream(uri))
                    input.use { stream ->
                        out.outputStream().use { output ->
                            while (true) {
                                checkActive()
                                val count = stream.read(buffer)
                                if (count < 0) break
                                check(count > 0)
                                output.write(buffer, 0, count)
                            }
                        }
                    }
                    if (out.isFile) {
                        staged.add(out.absolutePath)
                        true
                    } else {
                        false
                    }
                } catch (e: CancellationException) {
                    throw e
                } catch (_: Exception) {
                    checkActive()
                    false
                }
                if (!ok) failed++
            }
            checkActive()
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
    fun bindOrDiscard(
        stageDir: File,
        peersByTransfer: Map<String, String>,
        waitForIdle: Boolean = false,
        attempts: Set<String> = emptySet()
    ) {
        val owners = peersByTransfer.toMutableMap().apply { keys.removeAll(clearedWhileOffering) }
        if (owners.isNotEmpty() || waitForIdle) {
            pending[stageDir] = Owners(owners, waitForIdle, attempts.toMutableSet())
        } else {
            pending.remove(stageDir)
            stageDir.deleteRecursively()
        }
        if (!isPreparingSend()) clearedWhileOffering.clear()
    }

    /** A confirmed clear is authoritative even when the terminal snapshot was never observed. */
    @Synchronized
    fun releaseCleared(ids: Set<String>) {
        if (ids.isEmpty()) return
        if (isPreparingSend()) clearedWhileOffering.addAll(ids)
        val entries = pending.iterator()
        while (entries.hasNext()) {
            val (dir, owners) = entries.next()
            if (owners == null) continue
            owners.peersByTransfer.keys.removeAll(ids)
            if (owners.peersByTransfer.isEmpty() && !owners.waitForIdle) {
                entries.remove()
                dir.deleteRecursively()
            }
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
        val outgoing = transfers.filter { it.direction == "outgoing" }.groupBy { it.transferId }
        val paired by lazy(pairedIds)
        val now = SystemClock.elapsedRealtime()
        val idle = transfers.none {
            it.direction == "outgoing" && (it.status !in TERMINAL_STATUSES || it.needsSources)
        }
        val entries = pending.iterator()
        while (entries.hasNext()) {
            val (dir, owners) = entries.next()
            if (owners == null) continue
            owners.peersByTransfer.entries.removeAll { (id, peer) ->
                val matches = outgoing[id].orEmpty().filter { it.peerDeviceId == peer }
                if (matches.isNotEmpty()) owners.unpairedSince.remove(id)
                if (matches.size > 1) return@removeAll false
                val transfer = matches.singleOrNull()
                // A missing transfer alone is not proof of completion. Revocation removes
                // its native receipt, so check current Circle membership before cleanup.
                if (transfer == null) {
                    // A runtime interruption can leave an attempt with no transfer.
                    // Allow recovery to finish, then retire only idle, unseen attempts.
                    if (id in owners.attempts) {
                        idle && now >= owners.recoveryDeadline
                    } else if (paired?.contains(peer) == false) {
                        // Membership and transfer snapshots can arrive out of order.
                        val since = owners.unpairedSince.getOrPut(id) { now }
                        idle && now - since >= 300_000L
                    } else {
                        owners.unpairedSince.remove(id)
                        false
                    }
                } else {
                    owners.attempts.remove(id)
                    transfer.status in TERMINAL_STATUSES && !transfer.needsSources
                }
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
