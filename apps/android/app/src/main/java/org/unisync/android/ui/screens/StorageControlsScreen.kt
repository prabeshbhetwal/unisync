package org.unisync.android.ui.screens

import android.content.SharedPreferences
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.FilterChip
import androidx.compose.material3.FilterChipDefaults
import androidx.compose.material3.Icon
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.json.JSONArray
import org.json.JSONObject
import org.unisync.android.nativebridge.UniSyncBridge
import org.unisync.android.service.UniSyncForegroundService
import org.unisync.android.ui.components.PillStyle
import org.unisync.android.ui.components.SettingsDivider
import org.unisync.android.ui.components.SettingsGroup
import org.unisync.android.ui.components.UniSyncCard
import org.unisync.android.ui.components.UniSyncIconButton
import org.unisync.android.ui.components.UniSyncIcons
import org.unisync.android.ui.components.UniSyncPill
import org.unisync.android.ui.components.uniSyncFieldColors
import org.unisync.android.ui.state.ClipActions
import org.unisync.android.ui.state.formatBytes
import org.unisync.android.ui.theme.UniSyncCaption
import org.unisync.android.ui.theme.UniSyncPrefs
import org.unisync.android.ui.theme.UniSyncSpacing
import org.unisync.android.ui.theme.UniSyncTheme
import java.util.Locale

internal data class StoragePolicySnapshot(
    val mediaTtlDays: Int = StorageControlsProtocol.DEFAULT_MEDIA_TTL_DAYS,
    val maxStorageMb: Int = StorageControlsProtocol.DEFAULT_STORAGE_MB,
    val minMediaTtlDays: Int = StorageControlsProtocol.DEFAULT_MIN_MEDIA_TTL_DAYS,
    val maxMediaTtlDays: Int = StorageControlsProtocol.DEFAULT_MAX_MEDIA_TTL_DAYS,
    val minStorageMb: Int = StorageControlsProtocol.DEFAULT_MIN_STORAGE_MB,
    val maxStorageMbLimit: Int = StorageControlsProtocol.DEFAULT_MAX_STORAGE_MB_LIMIT,
    val defaultMediaTtlDays: Int = StorageControlsProtocol.DEFAULT_MEDIA_TTL_DAYS,
    val defaultStorageMb: Int = StorageControlsProtocol.DEFAULT_STORAGE_MB,
    val persisted: Boolean = false,
    val updatedAtMs: Long = 0L
)

internal data class StorageUsageSnapshot(
    val dataDirKnown: Boolean = false,
    val totalBytes: Long = 0L,
    val databaseBytes: Long = 0L,
    val blobsBytes: Long = 0L,
    val blobFileCount: Long = 0L,
    val clipboardCacheBytes: Long = 0L,
    val receivedTransfersBytes: Long = 0L,
    val maxStorageBytes: Long = StorageControlsProtocol.DEFAULT_STORAGE_MB.toLong() * StorageControlsProtocol.BYTES_PER_MB,
    val usagePercent: Double = 0.0,
    val totalItems: Long = 0L,
    val pinnedItems: Long = 0L,
    val unpinnedItems: Long = 0L,
    val activeOtps: Long = 0L
)

internal data class TransferControlsSnapshot(
    val activeCount: Long = 0L,
    val finishedCount: Long = 0L,
    val completedCount: Long = 0L,
    val declinedCount: Long = 0L,
    val cancelledCount: Long = 0L,
    val failedCount: Long = 0L,
    val totalCount: Long = 0L
)

internal data class PairingLockoutSnapshot(
    val resetSupported: Boolean = true,
    val statusReadable: Boolean = false,
    val maxFailedAttempts: Int = StorageControlsProtocol.DEFAULT_MAX_FAILED_ATTEMPTS
)

internal data class StorageControlsSnapshot(
    val policy: StoragePolicySnapshot = StoragePolicySnapshot(),
    val storage: StorageUsageSnapshot = StorageUsageSnapshot(),
    val transfers: TransferControlsSnapshot = TransferControlsSnapshot(),
    val pairingLockout: PairingLockoutSnapshot = PairingLockoutSnapshot()
)

internal data class SetPolicyResult(
    val saved: Boolean,
    val persisted: Boolean,
    val policy: StoragePolicySnapshot,
    val status: StorageControlsSnapshot?
)

internal data class GcRunResult(
    val removedBlobs: Long,
    val expiredItemsPurged: Long,
    val walCheckpointed: Boolean,
    val beforeBytes: Long,
    val afterBytes: Long,
    val reclaimedBytes: Long,
    val status: StorageControlsSnapshot?
)

internal data class ClearFinishedTransfersResult(
    val clearedCount: Long,
    val remainingActiveCount: Long,
    val status: StorageControlsSnapshot?
)

internal data class ClearUnpinnedResult(
    val clearedCount: Long,
    val preservedPinnedCount: Long,
    val deletedIds: List<String>,
    val localOnly: Boolean,
    val undoWindowSeconds: Int,
    val status: StorageControlsSnapshot?
)

internal data class RestoreItemsResult(
    val restoredCount: Long,
    val notRestoredCount: Long,
    val status: StorageControlsSnapshot?
)

internal data class ResetPairingLockoutResult(
    val reset: Boolean,
    val status: StorageControlsSnapshot?
)

internal data class PolicyDraftValidation(
    val mediaTtlDays: Int?,
    val maxStorageMb: Int?,
    val mediaTtlError: String?,
    val maxStorageError: String?,
    val isDirty: Boolean
) {
    val isValid: Boolean
        get() = mediaTtlDays != null &&
            maxStorageMb != null &&
            mediaTtlError == null &&
            maxStorageError == null

    val canSave: Boolean
        get() = isValid && isDirty
}

internal data class PendingUndoBanner(
    val deletedIds: List<String>,
    val clearedCount: Long,
    val preservedPinnedCount: Long,
    val localOnly: Boolean,
    val expiresAtEpochMs: Long
)

private enum class StorageControlBusyAction {
    SAVE_POLICY,
    RUN_GC,
    CLEAR_UNPINNED,
    RESTORE_ITEMS,
    CLEAR_TRANSFERS,
    RESET_LOCKOUT
}

private enum class StorageControlDialog {
    RUN_GC,
    CLEAR_UNPINNED,
    CLEAR_TRANSFERS,
    RESET_LOCKOUT
}

internal object StorageControlsProtocol {
    const val OP_STATUS = "controls.status"
    const val OP_SET_POLICY = "controls.set_policy"
    const val OP_RUN_GC = "controls.run_gc"
    const val OP_CLEAR_FINISHED_TRANSFERS = "controls.clear_finished_transfers"
    const val OP_CLEAR_UNPINNED = "controls.clear_unpinned"
    const val OP_RESTORE_ITEMS = "controls.restore_items"
    const val OP_RESET_PAIRING_LOCKOUT = "controls.reset_pairing_lockout"

    const val DEFAULT_MEDIA_TTL_DAYS = 7
    const val DEFAULT_STORAGE_MB = 2048
    const val DEFAULT_MIN_MEDIA_TTL_DAYS = 1
    const val DEFAULT_MAX_MEDIA_TTL_DAYS = 365
    const val DEFAULT_MIN_STORAGE_MB = 128
    const val DEFAULT_MAX_STORAGE_MB_LIMIT = 102400
    const val DEFAULT_UNDO_WINDOW_SECONDS = 120
    const val DEFAULT_MAX_FAILED_ATTEMPTS = 10
    const val BYTES_PER_MB = 1_048_576L
    private const val MAX_USAGE_PERCENT = 999.9

    val MEDIA_TTL_PRESETS: List<Int> = listOf(1, 7, 30, 90, 365)
    val STORAGE_LIMIT_MB_PRESETS: List<Int> = listOf(256, 512, 1024, 2048, 5120, 10240)

    fun unwrapPayload(raw: JSONObject): JSONObject {
        if (raw.has("ok")) {
            if (!raw.optBoolean("ok", true)) {
                val err = raw.optString("error").trim().takeIf { it.isNotEmpty() && it != "null" }
                    ?: "Storage controls request failed"
                throw IllegalStateException(err)
            }
            raw.optJSONObject("data")?.let { return it }
        }
        return raw
    }

    fun parsePolicy(json: JSONObject?): StoragePolicySnapshot {
        if (json == null) return StoragePolicySnapshot()
        val rawMinDays = json.optInt("min_media_ttl_days", DEFAULT_MIN_MEDIA_TTL_DAYS).coerceAtLeast(1)
        val rawMaxDays = json.optInt("max_media_ttl_days", DEFAULT_MAX_MEDIA_TTL_DAYS).coerceAtLeast(rawMinDays)
        val rawMinMb = json.optInt("min_storage_mb", DEFAULT_MIN_STORAGE_MB).coerceAtLeast(1)
        val rawMaxMb = json.optInt("max_storage_mb_limit", DEFAULT_MAX_STORAGE_MB_LIMIT).coerceAtLeast(rawMinMb)
        val defaultDays = json.optInt("default_media_ttl_days", DEFAULT_MEDIA_TTL_DAYS)
            .coerceIn(rawMinDays, rawMaxDays)
        val defaultMb = json.optInt("default_storage_mb", DEFAULT_STORAGE_MB)
            .coerceIn(rawMinMb, rawMaxMb)
        val days = json.optInt("media_ttl_days", defaultDays).coerceIn(rawMinDays, rawMaxDays)
        val storageMb = json.optInt("max_storage_mb", defaultMb).coerceIn(rawMinMb, rawMaxMb)
        return StoragePolicySnapshot(
            mediaTtlDays = days,
            maxStorageMb = storageMb,
            minMediaTtlDays = rawMinDays,
            maxMediaTtlDays = rawMaxDays,
            minStorageMb = rawMinMb,
            maxStorageMbLimit = rawMaxMb,
            defaultMediaTtlDays = defaultDays,
            defaultStorageMb = defaultMb,
            persisted = json.optBoolean("persisted", false),
            updatedAtMs = json.optLong("updated_at_ms", 0L).coerceAtLeast(0L)
        )
    }

    fun parseStatus(json: JSONObject): StorageControlsSnapshot {
        val policy = parsePolicy(json.optJSONObject("policy"))
        val storageJson = json.optJSONObject("storage")
        val transfersJson = json.optJSONObject("transfers")
        val lockoutJson = json.optJSONObject("pairing_lockout")

        val totalBytes = storageJson?.optLong("total_bytes", 0L)?.coerceAtLeast(0L) ?: 0L
        val defaultMaxBytes = policy.maxStorageMb.toLong() * BYTES_PER_MB
        val maxStorageBytes = storageJson?.optLong("max_storage_bytes", defaultMaxBytes)?.coerceAtLeast(0L)
            ?: defaultMaxBytes
        val rawPercent = if (storageJson != null && storageJson.has("usage_percent") && !storageJson.isNull("usage_percent")) {
            storageJson.optDouble("usage_percent", Double.NaN)
        } else {
            Double.NaN
        }
        val usagePercent = when {
            !rawPercent.isNaN() && !rawPercent.isInfinite() -> rawPercent.coerceIn(0.0, MAX_USAGE_PERCENT)
            maxStorageBytes > 0L -> ((totalBytes.toDouble() / maxStorageBytes.toDouble()) * 100.0)
                .coerceIn(0.0, MAX_USAGE_PERCENT)
            else -> 0.0
        }

        val storage = StorageUsageSnapshot(
            dataDirKnown = storageJson?.optBoolean("data_dir_known", false) ?: false,
            totalBytes = totalBytes,
            databaseBytes = storageJson?.optLong("database_bytes", 0L)?.coerceAtLeast(0L) ?: 0L,
            blobsBytes = storageJson?.optLong("blobs_bytes", 0L)?.coerceAtLeast(0L) ?: 0L,
            blobFileCount = storageJson?.optLong("blob_file_count", 0L)?.coerceAtLeast(0L) ?: 0L,
            clipboardCacheBytes = storageJson?.optLong("clipboard_cache_bytes", 0L)?.coerceAtLeast(0L) ?: 0L,
            receivedTransfersBytes = storageJson?.optLong("received_transfers_bytes", 0L)?.coerceAtLeast(0L) ?: 0L,
            maxStorageBytes = maxStorageBytes,
            usagePercent = usagePercent,
            totalItems = storageJson?.optLong("total_items", 0L)?.coerceAtLeast(0L) ?: 0L,
            pinnedItems = storageJson?.optLong("pinned_items", 0L)?.coerceAtLeast(0L) ?: 0L,
            unpinnedItems = storageJson?.optLong("unpinned_items", 0L)?.coerceAtLeast(0L) ?: 0L,
            activeOtps = storageJson?.optLong("active_otps", 0L)?.coerceAtLeast(0L) ?: 0L
        )

        val completed = transfersJson?.optLong("completed_count", 0L)?.coerceAtLeast(0L) ?: 0L
        val declined = transfersJson?.optLong("declined_count", 0L)?.coerceAtLeast(0L) ?: 0L
        val cancelled = transfersJson?.optLong("cancelled_count", 0L)?.coerceAtLeast(0L) ?: 0L
        val failed = transfersJson?.optLong("failed_count", 0L)?.coerceAtLeast(0L) ?: 0L
        val active = transfersJson?.optLong("active_count", 0L)?.coerceAtLeast(0L) ?: 0L
        val derivedFinished = completed + declined + cancelled + failed
        val finished = if (transfersJson != null && transfersJson.has("finished_count") && !transfersJson.isNull("finished_count")) {
            transfersJson.optLong("finished_count", derivedFinished).coerceAtLeast(0L)
        } else {
            derivedFinished
        }
        val totalTransfers = if (transfersJson != null && transfersJson.has("total_count") && !transfersJson.isNull("total_count")) {
            transfersJson.optLong("total_count", active + finished).coerceAtLeast(0L)
        } else {
            active + finished
        }

        val transfers = TransferControlsSnapshot(
            activeCount = active,
            finishedCount = finished,
            completedCount = completed,
            declinedCount = declined,
            cancelledCount = cancelled,
            failedCount = failed,
            totalCount = totalTransfers
        )

        val pairingLockout = PairingLockoutSnapshot(
            resetSupported = lockoutJson?.optBoolean("reset_supported", true) ?: true,
            statusReadable = lockoutJson?.optBoolean("status_readable", false) ?: false,
            maxFailedAttempts = lockoutJson?.optInt("max_failed_attempts", DEFAULT_MAX_FAILED_ATTEMPTS)
                ?.coerceAtLeast(1) ?: DEFAULT_MAX_FAILED_ATTEMPTS
        )

        return StorageControlsSnapshot(
            policy = policy,
            storage = storage,
            transfers = transfers,
            pairingLockout = pairingLockout
        )
    }

    fun parseSetPolicyResult(json: JSONObject): SetPolicyResult {
        val status = json.optJSONObject("status")?.let { parseStatus(it) }
        val policy = json.optJSONObject("policy")?.let { parsePolicy(it) }
            ?: status?.policy
            ?: StoragePolicySnapshot()
        return SetPolicyResult(
            saved = json.optBoolean("saved", false),
            persisted = json.optBoolean("persisted", policy.persisted),
            policy = policy,
            status = status
        )
    }

    fun parseGcResult(json: JSONObject): GcRunResult {
        val beforeBytes = json.optLong("before_bytes", 0L).coerceAtLeast(0L)
        val afterBytes = json.optLong("after_bytes", 0L).coerceAtLeast(0L)
        val reclaimed = if (json.has("reclaimed_bytes") && !json.isNull("reclaimed_bytes")) {
            json.optLong("reclaimed_bytes", 0L).coerceAtLeast(0L)
        } else {
            (beforeBytes - afterBytes).coerceAtLeast(0L)
        }
        return GcRunResult(
            removedBlobs = json.optLong("removed_blobs", 0L).coerceAtLeast(0L),
            expiredItemsPurged = json.optLong("expired_items_purged", 0L).coerceAtLeast(0L),
            walCheckpointed = json.optBoolean("wal_checkpointed", false),
            beforeBytes = beforeBytes,
            afterBytes = afterBytes,
            reclaimedBytes = reclaimed,
            status = json.optJSONObject("status")?.let { parseStatus(it) }
        )
    }

    fun parseClearFinishedTransfersResult(json: JSONObject): ClearFinishedTransfersResult =
        ClearFinishedTransfersResult(
            clearedCount = json.optLong("cleared_count", 0L).coerceAtLeast(0L),
            remainingActiveCount = json.optLong("remaining_active_count", 0L).coerceAtLeast(0L),
            status = json.optJSONObject("status")?.let { parseStatus(it) }
        )

    fun parseClearUnpinnedResult(json: JSONObject): ClearUnpinnedResult {
        val arr = json.optJSONArray("deleted_ids")
        val ids = buildList {
            if (arr != null) {
                for (i in 0 until arr.length()) {
                    val value = arr.optString(i).trim()
                    if (value.isNotEmpty() && value != "null") add(value)
                }
            }
        }.distinct()
        return ClearUnpinnedResult(
            clearedCount = json.optLong("cleared_count", ids.size.toLong()).coerceAtLeast(0L),
            preservedPinnedCount = json.optLong("preserved_pinned_count", 0L).coerceAtLeast(0L),
            deletedIds = ids,
            localOnly = json.optBoolean("local_only", false),
            undoWindowSeconds = json.optInt("undo_window_seconds", DEFAULT_UNDO_WINDOW_SECONDS).coerceAtLeast(0),
            status = json.optJSONObject("status")?.let { parseStatus(it) }
        )
    }

    fun parseRestoreItemsResult(json: JSONObject): RestoreItemsResult =
        RestoreItemsResult(
            restoredCount = json.optLong("restored_count", 0L).coerceAtLeast(0L),
            notRestoredCount = json.optLong("not_restored_count", 0L).coerceAtLeast(0L),
            status = json.optJSONObject("status")?.let { parseStatus(it) }
        )

    fun parseResetPairingLockoutResult(json: JSONObject): ResetPairingLockoutResult =
        ResetPairingLockoutResult(
            reset = json.optBoolean("reset", false),
            status = json.optJSONObject("status")?.let { parseStatus(it) }
        )

    fun parseStrictPositiveInt(raw: String): Int? {
        val trimmed = raw.trim()
        if (trimmed.isEmpty() || !trimmed.all { it in '0'..'9' }) return null
        return trimmed.toIntOrNull()
    }

    fun validatePolicyDraft(
        daysDraft: String,
        storageMbDraft: String,
        current: StoragePolicySnapshot
    ): PolicyDraftValidation {
        val parsedDays = parseStrictPositiveInt(daysDraft)
        val daysInRange = parsedDays != null && parsedDays in current.minMediaTtlDays..current.maxMediaTtlDays
        val daysError = if (daysInRange) {
            null
        } else {
            "Enter whole days from ${current.minMediaTtlDays} to ${current.maxMediaTtlDays}."
        }

        val parsedMb = parseStrictPositiveInt(storageMbDraft)
        val mbInRange = parsedMb != null && parsedMb in current.minStorageMb..current.maxStorageMbLimit
        val mbError = if (mbInRange) {
            null
        } else {
            "Enter a whole limit from ${current.minStorageMb} to ${current.maxStorageMbLimit} MB."
        }

        val validDays = parsedDays?.takeIf { daysInRange }
        val validMb = parsedMb?.takeIf { mbInRange }
        val isDirty = (parsedDays != current.mediaTtlDays) || (parsedMb != current.maxStorageMb)

        return PolicyDraftValidation(
            mediaTtlDays = validDays,
            maxStorageMb = validMb,
            mediaTtlError = daysError,
            maxStorageError = mbError,
            isDirty = isDirty
        )
    }

    fun shouldSyncPolicyDrafts(
        draftInitialized: Boolean,
        forceSyncDrafts: Boolean,
        previousPolicy: StoragePolicySnapshot?,
        daysDraft: String,
        storageMbDraft: String
    ): Boolean {
        if (!draftInitialized || forceSyncDrafts) return true
        if (previousPolicy == null) return false
        return !validatePolicyDraft(daysDraft, storageMbDraft, previousPolicy).isDirty
    }

    fun buildSetPolicyArgs(mediaTtlDays: Int, maxStorageMb: Int): JSONObject =
        JSONObject()
            .put("media_ttl_days", mediaTtlDays)
            .put("max_storage_mb", maxStorageMb)

    fun buildConfirmArgs(): JSONObject =
        JSONObject().put("confirm", true)

    fun buildClearUnpinnedArgs(localOnly: Boolean): JSONObject =
        JSONObject()
            .put("confirm", true)
            .put("local_only", localOnly)

    fun buildRestoreItemsArgs(itemIds: List<String>): JSONObject {
        val clean = itemIds.map { it.trim() }.filter { it.isNotEmpty() }.distinct()
        val array = JSONArray()
        clean.forEach { array.put(it) }
        return JSONObject().put("item_ids", array)
    }

    fun usageProgressRatio(storage: StorageUsageSnapshot): Float {
        val raw = when {
            storage.maxStorageBytes > 0L && storage.totalBytes > 0L ->
                storage.totalBytes.toDouble() / storage.maxStorageBytes.toDouble()
            !storage.usagePercent.isNaN() && !storage.usagePercent.isInfinite() ->
                storage.usagePercent / 100.0
            else -> 0.0
        }
        if (raw.isNaN() || raw.isInfinite()) return 0f
        return raw.coerceIn(0.0, 1.0).toFloat()
    }

    fun usagePercentLabel(storage: StorageUsageSnapshot): String {
        val pct = if (storage.usagePercent.isNaN() || storage.usagePercent.isInfinite()) {
            0.0
        } else {
            storage.usagePercent.coerceIn(0.0, MAX_USAGE_PERCENT)
        }
        return when {
            pct <= 0.0 -> "0%"
            pct < 0.1 -> "<0.1%"
            else -> String.format(Locale.ROOT, "%.1f%%", pct)
        }
    }

    fun formatRetentionPresetLabel(days: Int): String = "${days}d"

    fun formatStoragePresetLabel(mb: Int): String =
        if (mb >= 1024 && mb % 1024 == 0) "${mb / 1024} GB" else "$mb MB"

    fun formatCountdown(remainingSeconds: Int): String {
        val clamped = remainingSeconds.coerceAtLeast(0)
        val mins = clamped / 60
        val secs = clamped % 60
        return String.format(Locale.ROOT, "%d:%02d", mins, secs)
    }

    fun formatGcSummary(result: GcRunResult): String {
        val parts = mutableListOf(
            "Reclaimed ${formatBytes(result.reclaimedBytes)}",
            "${result.removedBlobs} ${if (result.removedBlobs == 1L) "blob" else "blobs"} removed",
            "${result.expiredItemsPurged} expired ${if (result.expiredItemsPurged == 1L) "item" else "items"} purged"
        )
        if (result.walCheckpointed) {
            parts.add("Database compacted")
        }
        return parts.joinToString(" · ")
    }

    fun formatBridgeError(error: Throwable?, fallback: String): String {
        if (error is UnsatisfiedLinkError) {
            return "Storage controls are unavailable in this build."
        }
        val raw = error?.message?.trim().orEmpty()
        if (raw.isEmpty() || raw.equals("null", ignoreCase = true)) {
            return fallback
        }
        val cleaned = raw.substringAfter("IllegalStateException: ", raw).trim()
        return cleaned.ifEmpty { fallback }
    }
}

private suspend fun invokeStorageControl(
    operation: String,
    args: JSONObject = JSONObject()
): Result<JSONObject> = withContext(Dispatchers.IO) {
    try {
        Result.success(StorageControlsProtocol.unwrapPayload(UniSyncBridge.workspace(operation, args)))
    } catch (e: CancellationException) {
        throw e
    } catch (e: Throwable) {
        Result.failure(e)
    }
}

/**
 * Storage, retention, transfer history cleanup, and pairing lockout controls (PRO-81).
 * Outer navigation, title, and back affordance are provided by the host scaffold.
 */
@OptIn(ExperimentalLayoutApi::class)
@Composable
fun StorageControlsScreen(
    actions: ClipActions,
    modifier: Modifier = Modifier
) {
    val c = UniSyncTheme.colors
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    val stateVersion by UniSyncBridge.stateVersion.collectAsStateWithLifecycle()
    val engineState by UniSyncForegroundService.engineState.collectAsStateWithLifecycle()

    var snapshot by remember { mutableStateOf<StorageControlsSnapshot?>(null) }
    var loading by remember { mutableStateOf(false) }
    var loadError by remember { mutableStateOf<String?>(null) }
    var manualRefreshNonce by remember { mutableIntStateOf(0) }
    var busyAction by remember { mutableStateOf<StorageControlBusyAction?>(null) }
    var lastGcResult by remember { mutableStateOf<GcRunResult?>(null) }
    var pendingUndo by remember { mutableStateOf<PendingUndoBanner?>(null) }
    var undoRemainingSeconds by remember { mutableIntStateOf(0) }
    var activeDialog by remember { mutableStateOf<StorageControlDialog?>(null) }

    var daysDraft by rememberSaveable { mutableStateOf("") }
    var storageMbDraft by rememberSaveable { mutableStateOf("") }
    var draftInitialized by rememberSaveable { mutableStateOf(false) }

    var localOnlyDeletes by remember {
        mutableStateOf(UniSyncPrefs.getBoolean(context, UniSyncPrefs.KEY_LOCAL_ONLY_DELETES, false))
    }

    DisposableEffect(context) {
        val sp = UniSyncPrefs.prefs(context)
        val listener = SharedPreferences.OnSharedPreferenceChangeListener { _, key ->
            if (key == null || key == UniSyncPrefs.KEY_LOCAL_ONLY_DELETES) {
                localOnlyDeletes = UniSyncPrefs.getBoolean(context, UniSyncPrefs.KEY_LOCAL_ONLY_DELETES, false)
            }
        }
        sp.registerOnSharedPreferenceChangeListener(listener)
        localOnlyDeletes = UniSyncPrefs.getBoolean(context, UniSyncPrefs.KEY_LOCAL_ONLY_DELETES, false)
        onDispose { sp.unregisterOnSharedPreferenceChangeListener(listener) }
    }

    fun applySnapshot(next: StorageControlsSnapshot, forceSyncDrafts: Boolean = false) {
        val previousPolicy = snapshot?.policy
        snapshot = next
        loadError = null
        if (
            StorageControlsProtocol.shouldSyncPolicyDrafts(
                draftInitialized = draftInitialized,
                forceSyncDrafts = forceSyncDrafts,
                previousPolicy = previousPolicy,
                daysDraft = daysDraft,
                storageMbDraft = storageMbDraft
            )
        ) {
            daysDraft = next.policy.mediaTtlDays.toString()
            storageMbDraft = next.policy.maxStorageMb.toString()
            draftInitialized = true
        }
    }

    LaunchedEffect(stateVersion, engineState, manualRefreshNonce) {
        if (engineState == UniSyncForegroundService.EngineState.STARTING && snapshot == null && manualRefreshNonce == 0) {
            loading = false
            loadError = null
            return@LaunchedEffect
        }
        if (engineState != UniSyncForegroundService.EngineState.READY && manualRefreshNonce == 0) {
            if (snapshot == null) {
                loading = false
                loadError = "Sync engine is not running yet. Tap Retry once sync starts."
            }
            return@LaunchedEffect
        }
        loading = true
        val result = try {
            invokeStorageControl(StorageControlsProtocol.OP_STATUS)
        } finally {
            loading = false
        }
        result.onSuccess { data ->
            applySnapshot(StorageControlsProtocol.parseStatus(data))
        }.onFailure { err ->
            loadError = StorageControlsProtocol.formatBridgeError(
                err,
                "Couldn't load storage and transfer controls."
            )
        }
    }

    LaunchedEffect(pendingUndo) {
        val banner = pendingUndo ?: run {
            undoRemainingSeconds = 0
            return@LaunchedEffect
        }
        while (true) {
            val remaining = ((banner.expiresAtEpochMs - System.currentTimeMillis()) / 1000L)
                .toInt()
                .coerceAtLeast(0)
            undoRemainingSeconds = remaining
            if (remaining <= 0) {
                pendingUndo = null
                break
            }
            delay(1_000L)
        }
    }

    fun runSavePolicy(mediaTtlDays: Int, maxStorageMb: Int) {
        if (busyAction != null) return
        busyAction = StorageControlBusyAction.SAVE_POLICY
        scope.launch {
            val result = try {
                invokeStorageControl(
                    StorageControlsProtocol.OP_SET_POLICY,
                    StorageControlsProtocol.buildSetPolicyArgs(mediaTtlDays, maxStorageMb)
                )
            } finally {
                busyAction = null
            }
            result.onSuccess { raw ->
                val parsed = StorageControlsProtocol.parseSetPolicyResult(raw)
                val updated = parsed.status ?: snapshot?.copy(policy = parsed.policy)
                if (updated != null) {
                    applySnapshot(updated, forceSyncDrafts = parsed.saved)
                } else {
                    manualRefreshNonce++
                }
                if (parsed.saved) {
                    actions.confirmFeedback()
                    actions.message(
                        if (parsed.persisted) "Storage policy saved"
                        else "Storage policy applied for this session"
                    )
                } else {
                    actions.rejectFeedback()
                    actions.message("Couldn't save storage policy.")
                }
            }.onFailure { err ->
                actions.rejectFeedback()
                actions.message(
                    StorageControlsProtocol.formatBridgeError(err, "Couldn't save storage policy.")
                )
            }
        }
    }

    fun runSafeGc() {
        if (busyAction != null) return
        busyAction = StorageControlBusyAction.RUN_GC
        scope.launch {
            val result = try {
                invokeStorageControl(
                    StorageControlsProtocol.OP_RUN_GC,
                    StorageControlsProtocol.buildConfirmArgs()
                )
            } finally {
                busyAction = null
            }
            result.onSuccess { raw ->
                val parsed = StorageControlsProtocol.parseGcResult(raw)
                lastGcResult = parsed
                parsed.status?.let { applySnapshot(it) } ?: run { manualRefreshNonce++ }
                actions.confirmFeedback()
                actions.message("Cleanup finished · Reclaimed ${formatBytes(parsed.reclaimedBytes)}")
            }.onFailure { err ->
                actions.rejectFeedback()
                actions.message(
                    StorageControlsProtocol.formatBridgeError(err, "Couldn't run storage cleanup.")
                )
            }
        }
    }

    fun runClearUnpinned() {
        if (busyAction != null) return
        val localOnly = localOnlyDeletes
        busyAction = StorageControlBusyAction.CLEAR_UNPINNED
        scope.launch {
            val result = try {
                invokeStorageControl(
                    StorageControlsProtocol.OP_CLEAR_UNPINNED,
                    StorageControlsProtocol.buildClearUnpinnedArgs(localOnly)
                )
            } finally {
                busyAction = null
            }
            result.onSuccess { raw ->
                val parsed = StorageControlsProtocol.parseClearUnpinnedResult(raw)
                parsed.status?.let { applySnapshot(it) } ?: run { manualRefreshNonce++ }
                if (parsed.deletedIds.isNotEmpty() && parsed.undoWindowSeconds > 0) {
                    undoRemainingSeconds = parsed.undoWindowSeconds
                    pendingUndo = PendingUndoBanner(
                        deletedIds = parsed.deletedIds,
                        clearedCount = parsed.clearedCount,
                        preservedPinnedCount = parsed.preservedPinnedCount,
                        localOnly = parsed.localOnly,
                        expiresAtEpochMs = System.currentTimeMillis() + parsed.undoWindowSeconds * 1000L
                    )
                }
                actions.confirmFeedback()
                actions.message(
                    if (parsed.clearedCount == 0L) "No unpinned clips to clear"
                    else "Cleared ${parsed.clearedCount} unpinned clip(s)"
                )
            }.onFailure { err ->
                actions.rejectFeedback()
                actions.message(
                    StorageControlsProtocol.formatBridgeError(err, "Couldn't clear unpinned history.")
                )
            }
        }
    }

    fun runRestoreUndo(banner: PendingUndoBanner) {
        if (busyAction != null || banner.deletedIds.isEmpty()) return
        busyAction = StorageControlBusyAction.RESTORE_ITEMS
        scope.launch {
            val result = try {
                invokeStorageControl(
                    StorageControlsProtocol.OP_RESTORE_ITEMS,
                    StorageControlsProtocol.buildRestoreItemsArgs(banner.deletedIds)
                )
            } finally {
                busyAction = null
            }
            result.onSuccess { raw ->
                val parsed = StorageControlsProtocol.parseRestoreItemsResult(raw)
                parsed.status?.let { applySnapshot(it) } ?: run { manualRefreshNonce++ }
                pendingUndo = null
                actions.confirmFeedback()
                actions.message(
                    when {
                        parsed.restoredCount > 0L && parsed.notRestoredCount == 0L ->
                            "Restored ${parsed.restoredCount} clip(s)"
                        parsed.restoredCount > 0L ->
                            "Restored ${parsed.restoredCount} clip(s); ${parsed.notRestoredCount} expired"
                        else ->
                            "Undo window expired before items could be restored"
                    }
                )
            }.onFailure { err ->
                actions.rejectFeedback()
                actions.message(
                    StorageControlsProtocol.formatBridgeError(err, "Couldn't restore cleared clips.")
                )
            }
        }
    }

    fun runClearFinishedTransfers() {
        if (busyAction != null) return
        busyAction = StorageControlBusyAction.CLEAR_TRANSFERS
        scope.launch {
            val result = try {
                invokeStorageControl(
                    StorageControlsProtocol.OP_CLEAR_FINISHED_TRANSFERS,
                    StorageControlsProtocol.buildConfirmArgs()
                )
            } finally {
                busyAction = null
            }
            result.onSuccess { raw ->
                val parsed = StorageControlsProtocol.parseClearFinishedTransfersResult(raw)
                parsed.status?.let { applySnapshot(it) } ?: run { manualRefreshNonce++ }
                actions.confirmFeedback()
                actions.message(
                    if (parsed.clearedCount == 0L) "No finished transfers to clear"
                    else "Cleared ${parsed.clearedCount} finished transfer(s)"
                )
            }.onFailure { err ->
                actions.rejectFeedback()
                actions.message(
                    StorageControlsProtocol.formatBridgeError(err, "Couldn't clear finished transfers.")
                )
            }
        }
    }

    fun runResetPairingLockout() {
        if (busyAction != null) return
        busyAction = StorageControlBusyAction.RESET_LOCKOUT
        scope.launch {
            val result = try {
                invokeStorageControl(
                    StorageControlsProtocol.OP_RESET_PAIRING_LOCKOUT,
                    StorageControlsProtocol.buildConfirmArgs()
                )
            } finally {
                busyAction = null
            }
            result.onSuccess { raw ->
                val parsed = StorageControlsProtocol.parseResetPairingLockoutResult(raw)
                parsed.status?.let { applySnapshot(it) } ?: run { manualRefreshNonce++ }
                if (parsed.reset) {
                    actions.confirmFeedback()
                    actions.message("Pairing lockout counter reset")
                } else {
                    actions.rejectFeedback()
                    actions.message("Couldn't reset pairing lockout")
                }
            }.onFailure { err ->
                actions.rejectFeedback()
                actions.message(
                    StorageControlsProtocol.formatBridgeError(err, "Couldn't reset pairing lockout.")
                )
            }
        }
    }

    val currentSnapshot = snapshot
    val dialog = activeDialog
    if (dialog != null && currentSnapshot != null) {
        StorageControlConfirmationDialog(
            dialog = dialog,
            snapshot = currentSnapshot,
            localOnlyDeletes = localOnlyDeletes,
            onDismiss = { activeDialog = null },
            onConfirm = {
                activeDialog = null
                when (dialog) {
                    StorageControlDialog.RUN_GC -> runSafeGc()
                    StorageControlDialog.CLEAR_UNPINNED -> runClearUnpinned()
                    StorageControlDialog.CLEAR_TRANSFERS -> runClearFinishedTransfers()
                    StorageControlDialog.RESET_LOCKOUT -> runResetPairingLockout()
                }
            }
        )
    }

    LazyColumn(
        modifier = modifier
            .fillMaxSize()
            .imePadding(),
        contentPadding = PaddingValues(
            start = UniSyncSpacing.screen,
            end = UniSyncSpacing.screen,
            top = 8.dp,
            bottom = 32.dp
        ),
        verticalArrangement = Arrangement.spacedBy(UniSyncSpacing.sectionGap)
    ) {
        if (currentSnapshot == null) {
            item(key = "controls-initial-state") {
                UniSyncCard(modifier = Modifier.fillMaxWidth()) {
                    if (loading || engineState == UniSyncForegroundService.EngineState.STARTING) {
                        Row(
                            modifier = Modifier.fillMaxWidth(),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(12.dp)
                        ) {
                            CircularProgressIndicator(
                                modifier = Modifier.size(18.dp),
                                strokeWidth = 2.dp,
                                color = c.accent.fg
                            )
                            Text(
                                text = if (engineState == UniSyncForegroundService.EngineState.STARTING) {
                                    "Waiting for sync engine to start…"
                                } else {
                                    "Loading storage and transfer controls…"
                                },
                                style = MaterialTheme.typography.bodyMedium,
                                color = c.text.secondary
                            )
                        }
                    } else {
                        Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
                            Row(
                                verticalAlignment = Alignment.CenterVertically,
                                horizontalArrangement = Arrangement.spacedBy(8.dp)
                            ) {
                                Icon(
                                    imageVector = UniSyncIcons.Warning,
                                    contentDescription = null,
                                    tint = c.status.warning.fg,
                                    modifier = Modifier.size(18.dp)
                                )
                                Text(
                                    text = "Controls unavailable",
                                    style = MaterialTheme.typography.titleSmall,
                                    color = c.text.primary
                                )
                            }
                            Text(
                                text = loadError ?: "Storage and transfer controls are unavailable right now.",
                                style = MaterialTheme.typography.bodySmall,
                                color = c.text.secondary
                            )
                            OutlinedButton(
                                onClick = { manualRefreshNonce++ },
                                modifier = Modifier.heightIn(min = 48.dp)
                            ) {
                                Text("Retry")
                            }
                        }
                    }
                }
            }
            return@LazyColumn
        }

        if (loadError != null) {
            item(key = "controls-refresh-error") {
                UniSyncCard(
                    modifier = Modifier.fillMaxWidth(),
                    containerColor = c.e2ee.attention.bg,
                    borderColor = c.e2ee.attention.border
                ) {
                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(10.dp)
                    ) {
                        Icon(
                            imageVector = UniSyncIcons.Warning,
                            contentDescription = null,
                            tint = c.e2ee.attention.fg,
                            modifier = Modifier.size(18.dp)
                        )
                        Text(
                            text = loadError.orEmpty(),
                            style = MaterialTheme.typography.bodySmall,
                            color = c.text.primary,
                            modifier = Modifier.weight(1f)
                        )
                        TextButton(
                            onClick = { manualRefreshNonce++ },
                            modifier = Modifier.heightIn(min = 48.dp)
                        ) {
                            Text("Retry", color = c.e2ee.attention.fg)
                        }
                    }
                }
            }
        }

        val storage = currentSnapshot.storage
        val policy = currentSnapshot.policy
        val transfers = currentSnapshot.transfers
        val pairingLockout = currentSnapshot.pairingLockout
        val validation = StorageControlsProtocol.validatePolicyDraft(daysDraft, storageMbDraft, policy)
        val isBusy = busyAction != null

        // 1. Storage Overview
        item(key = "storage-overview") {
            val usageRatio = StorageControlsProtocol.usageProgressRatio(storage)
            val usageLabel = StorageControlsProtocol.usagePercentLabel(storage)
            val usagePillStyle = when {
                storage.usagePercent >= 95.0 -> PillStyle.DANGER
                storage.usagePercent >= 80.0 -> PillStyle.WARNING
                else -> PillStyle.ACCENT
            }
            val barColor = when {
                storage.usagePercent >= 95.0 -> c.status.danger.solid
                storage.usagePercent >= 80.0 -> c.status.warning.solid
                else -> c.accent.solid
            }

            SettingsGroup("Storage overview", UniSyncIcons.Storage) {
                Column(
                    modifier = Modifier.padding(vertical = 8.dp),
                    verticalArrangement = Arrangement.spacedBy(12.dp)
                ) {
                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(8.dp)
                    ) {
                        Column(
                            modifier = Modifier.weight(1f),
                            verticalArrangement = Arrangement.spacedBy(2.dp)
                        ) {
                            Text(
                                text = "${formatBytes(storage.totalBytes)} of ${formatBytes(storage.maxStorageBytes)}",
                                style = MaterialTheme.typography.titleSmall,
                                color = c.text.primary
                            )
                            Text(
                                text = if (loading) "Refreshing usage…" else "Local encrypted vault usage",
                                style = UniSyncCaption,
                                color = c.text.secondary
                            )
                        }
                        UniSyncPill(text = usageLabel, style = usagePillStyle, uppercase = false)
                        UniSyncIconButton(
                            icon = UniSyncIcons.Syncing,
                            contentDescription = "Refresh storage usage",
                            onClick = { if (!loading) manualRefreshNonce++ },
                            tint = if (loading) c.text.disabled else c.text.secondary
                        )
                    }

                    LinearProgressIndicator(
                        progress = { usageRatio },
                        color = barColor,
                        trackColor = c.surface.overlay,
                        modifier = Modifier
                            .fillMaxWidth()
                            .height(8.dp)
                            .clip(CircleShape)
                            .semantics {
                                contentDescription = "Vault storage used: $usageLabel, ${formatBytes(storage.totalBytes)} of ${formatBytes(storage.maxStorageBytes)}"
                            }
                    )

                    if (!storage.dataDirKnown) {
                        InlineNoticeBox(
                            icon = UniSyncIcons.Info,
                            text = "Local vault folder isn't registered yet. Disk size breakdowns will update once storage initialization finishes.",
                            fg = c.e2ee.attention.fg,
                            bg = c.e2ee.attention.bg,
                            border = c.e2ee.attention.border
                        )
                    }

                    SettingsDivider()

                    StorageMetricRow(label = "Database", value = formatBytes(storage.databaseBytes))
                    StorageMetricRow(
                        label = "Encrypted blobs",
                        subtitle = "${storage.blobFileCount} ${if (storage.blobFileCount == 1L) "file" else "files"}",
                        value = formatBytes(storage.blobsBytes)
                    )
                    StorageMetricRow(label = "Clipboard cache", value = formatBytes(storage.clipboardCacheBytes))
                    StorageMetricRow(label = "Received transfers", value = formatBytes(storage.receivedTransfersBytes))

                    SettingsDivider()

                    Text(
                        text = "Vault items",
                        style = MaterialTheme.typography.labelLarge,
                        color = c.text.primary
                    )
                    FlowRow(
                        modifier = Modifier.fillMaxWidth(),
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                        verticalArrangement = Arrangement.spacedBy(8.dp)
                    ) {
                        CountStatChip(label = "Total clips", count = storage.totalItems)
                        CountStatChip(
                            label = "Pinned (protected)",
                            count = storage.pinnedItems,
                            icon = UniSyncIcons.Pin,
                            accentTint = true
                        )
                        CountStatChip(label = "Unpinned", count = storage.unpinnedItems)
                        CountStatChip(label = "Active OTPs", count = storage.activeOtps)
                    }
                }
            }
        }

        // 2. Vault Retention & Storage Policy
        item(key = "vault-policy") {
            SettingsGroup("Vault retention & storage policy", UniSyncIcons.Rules) {
                Column(
                    modifier = Modifier.padding(vertical = 8.dp),
                    verticalArrangement = Arrangement.spacedBy(12.dp)
                ) {
                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(8.dp)
                    ) {
                        Text(
                            text = "Retention rules",
                            style = MaterialTheme.typography.titleSmall,
                            color = c.text.primary,
                            modifier = Modifier.weight(1f)
                        )
                        UniSyncPill(
                            text = if (policy.persisted) "Persisted" else "Session only",
                            style = if (policy.persisted) PillStyle.SUCCESS else PillStyle.WARNING,
                            uppercase = false
                        )
                    }

                    Text(
                        text = "Automatic cleanup runs in the background and always protects pinned, tagged, and offline-kept items.",
                        style = MaterialTheme.typography.bodySmall,
                        color = c.text.secondary
                    )

                    // Keep media (days)
                    Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
                        Row(
                            modifier = Modifier.fillMaxWidth(),
                            horizontalArrangement = Arrangement.SpaceBetween,
                            verticalAlignment = Alignment.CenterVertically
                        ) {
                            Text(
                                text = "Keep media (days)",
                                style = MaterialTheme.typography.labelLarge,
                                color = c.text.primary
                            )
                            Text(
                                text = "${policy.minMediaTtlDays}–${policy.maxMediaTtlDays} days",
                                style = UniSyncCaption,
                                color = c.text.tertiary
                            )
                        }
                        FlowRow(
                            modifier = Modifier.fillMaxWidth(),
                            horizontalArrangement = Arrangement.spacedBy(8.dp),
                            verticalArrangement = Arrangement.spacedBy(4.dp)
                        ) {
                            StorageControlsProtocol.MEDIA_TTL_PRESETS.forEach { presetDays ->
                                val selected = validation.mediaTtlDays == presetDays
                                PolicyPresetChip(
                                    label = StorageControlsProtocol.formatRetentionPresetLabel(presetDays),
                                    selected = selected,
                                    enabled = !isBusy,
                                    onClick = { daysDraft = presetDays.toString() }
                                )
                            }
                        }
                        OutlinedTextField(
                            value = daysDraft,
                            onValueChange = { daysDraft = it },
                            label = { Text("Keep media (days)") },
                            singleLine = true,
                            enabled = !isBusy,
                            isError = validation.mediaTtlError != null,
                            supportingText = validation.mediaTtlError?.let { errText ->
                                { Text(errText, color = c.status.danger.fg) }
                            },
                            keyboardOptions = KeyboardOptions(
                                keyboardType = KeyboardType.Number,
                                imeAction = ImeAction.Next
                            ),
                            shape = RoundedCornerShape(8.dp),
                            colors = uniSyncFieldColors(),
                            modifier = Modifier.fillMaxWidth()
                        )
                    }

                    SettingsDivider()

                    // Storage limit (MB)
                    Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
                        Row(
                            modifier = Modifier.fillMaxWidth(),
                            horizontalArrangement = Arrangement.SpaceBetween,
                            verticalAlignment = Alignment.CenterVertically
                        ) {
                            Text(
                                text = "Storage limit (MB)",
                                style = MaterialTheme.typography.labelLarge,
                                color = c.text.primary
                            )
                            Text(
                                text = "${policy.minStorageMb}–${policy.maxStorageMbLimit} MB",
                                style = UniSyncCaption,
                                color = c.text.tertiary
                            )
                        }
                        FlowRow(
                            modifier = Modifier.fillMaxWidth(),
                            horizontalArrangement = Arrangement.spacedBy(8.dp),
                            verticalArrangement = Arrangement.spacedBy(4.dp)
                        ) {
                            StorageControlsProtocol.STORAGE_LIMIT_MB_PRESETS.forEach { presetMb ->
                                val selected = validation.maxStorageMb == presetMb
                                PolicyPresetChip(
                                    label = StorageControlsProtocol.formatStoragePresetLabel(presetMb),
                                    selected = selected,
                                    enabled = !isBusy,
                                    onClick = { storageMbDraft = presetMb.toString() }
                                )
                            }
                        }
                        OutlinedTextField(
                            value = storageMbDraft,
                            onValueChange = { storageMbDraft = it },
                            label = { Text("Storage limit (MB)") },
                            singleLine = true,
                            enabled = !isBusy,
                            isError = validation.maxStorageError != null,
                            supportingText = {
                                val errText = validation.maxStorageError
                                if (errText != null) {
                                    Text(errText, color = c.status.danger.fg)
                                } else {
                                    val validMb = validation.maxStorageMb
                                    if (validMb != null) {
                                        Text(
                                            text = "Maximum vault size: ${formatBytes(validMb.toLong() * StorageControlsProtocol.BYTES_PER_MB)}",
                                            color = c.text.secondary
                                        )
                                    }
                                }
                            },
                            keyboardOptions = KeyboardOptions(
                                keyboardType = KeyboardType.Number,
                                imeAction = ImeAction.Done
                            ),
                            shape = RoundedCornerShape(8.dp),
                            colors = uniSyncFieldColors(),
                            modifier = Modifier.fillMaxWidth()
                        )
                    }

                    FlowRow(
                        modifier = Modifier.fillMaxWidth(),
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                        verticalArrangement = Arrangement.spacedBy(8.dp)
                    ) {
                        Button(
                            onClick = {
                                val days = validation.mediaTtlDays ?: return@Button
                                val mb = validation.maxStorageMb ?: return@Button
                                runSavePolicy(days, mb)
                            },
                            enabled = validation.canSave && !isBusy,
                            colors = ButtonDefaults.buttonColors(
                                containerColor = c.accent.solid,
                                contentColor = c.accent.onSolid,
                                disabledContainerColor = c.surface.overlay,
                                disabledContentColor = c.text.disabled
                            ),
                            modifier = Modifier.heightIn(min = 48.dp)
                        ) {
                            Text(
                                if (busyAction == StorageControlBusyAction.SAVE_POLICY) "Saving…" else "Save Policy"
                            )
                        }
                        if (validation.isDirty && !isBusy) {
                            TextButton(
                                onClick = {
                                    daysDraft = policy.mediaTtlDays.toString()
                                    storageMbDraft = policy.maxStorageMb.toString()
                                },
                                modifier = Modifier.heightIn(min = 48.dp)
                            ) {
                                Text("Reset", color = c.text.secondary)
                            }
                        }
                    }
                }
            }
        }

        // 3. Safe Storage Cleanup
        item(key = "safe-cleanup") {
            SettingsGroup("Safe storage cleanup", UniSyncIcons.Delete) {
                Column(
                    modifier = Modifier.padding(vertical = 8.dp),
                    verticalArrangement = Arrangement.spacedBy(12.dp)
                ) {
                    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                        Text(
                            text = "Garbage collection & database compaction",
                            style = MaterialTheme.typography.titleSmall,
                            color = c.text.primary
                        )
                        Text(
                            text = "Purges expired items, removes unreferenced encrypted blobs, trims evicted cache, and checkpoints the database. Pinned, tagged, and offline-kept items are protected.",
                            style = MaterialTheme.typography.bodySmall,
                            color = c.text.secondary
                        )
                        OutlinedButton(
                            onClick = { activeDialog = StorageControlDialog.RUN_GC },
                            enabled = !isBusy,
                            modifier = Modifier
                                .fillMaxWidth()
                                .heightIn(min = 48.dp)
                        ) {
                            Text(
                                if (busyAction == StorageControlBusyAction.RUN_GC) "Running cleanup…"
                                else "Run Safe Cleanup (GC)"
                            )
                        }
                        lastGcResult?.let { gc ->
                            InlineNoticeBox(
                                icon = UniSyncIcons.CheckCircle,
                                text = StorageControlsProtocol.formatGcSummary(gc),
                                fg = c.e2ee.online.fg,
                                bg = c.e2ee.online.bg,
                                border = c.e2ee.online.border
                            )
                        }
                    }

                    SettingsDivider()

                    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                        Row(
                            modifier = Modifier.fillMaxWidth(),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(8.dp)
                        ) {
                            Text(
                                text = "Unpinned clipboard history",
                                style = MaterialTheme.typography.titleSmall,
                                color = c.text.primary,
                                modifier = Modifier.weight(1f)
                            )
                            UniSyncPill(
                                text = "${storage.unpinnedItems} unpinned",
                                style = if (storage.unpinnedItems > 0L) PillStyle.NEUTRAL else PillStyle.SUCCESS,
                                uppercase = false
                            )
                        }
                        Text(
                            text = "Removes unpinned clips while keeping ${storage.pinnedItems} pinned ${if (storage.pinnedItems == 1L) "clip" else "clips"} safe. You can undo for 2 minutes after clearing.",
                            style = MaterialTheme.typography.bodySmall,
                            color = c.text.secondary
                        )
                        Text(
                            text = if (localOnlyDeletes) {
                                "Follows Settings → Sync: Local-only deletes is ON (this device only)."
                            } else {
                                "Follows Settings → Sync: Deletes sync across your paired Circle."
                            },
                            style = UniSyncCaption,
                            color = c.text.tertiary
                        )

                        val canClearUnpinned = storage.unpinnedItems > 0L && !isBusy
                        OutlinedButton(
                            onClick = { activeDialog = StorageControlDialog.CLEAR_UNPINNED },
                            enabled = canClearUnpinned,
                            colors = ButtonDefaults.outlinedButtonColors(
                                contentColor = c.status.danger.fg,
                                disabledContentColor = c.text.disabled
                            ),
                            border = BorderStroke(
                                1.dp,
                                if (canClearUnpinned) c.status.danger.fg.copy(alpha = 0.55f) else c.border.subtle
                            ),
                            modifier = Modifier
                                .fillMaxWidth()
                                .heightIn(min = 48.dp)
                        ) {
                            Text(
                                if (busyAction == StorageControlBusyAction.CLEAR_UNPINNED) "Clearing unpinned history…"
                                else "Clear Unpinned Clipboard History"
                            )
                        }

                        val banner = pendingUndo
                        if (banner != null && undoRemainingSeconds > 0) {
                            UndoClearBanner(
                                banner = banner,
                                remainingSeconds = undoRemainingSeconds,
                                restoring = busyAction == StorageControlBusyAction.RESTORE_ITEMS,
                                enabled = !isBusy,
                                onUndo = { runRestoreUndo(banner) }
                            )
                        }
                    }
                }
            }
        }

        // 4. Transfer History Cleanup
        item(key = "transfer-history") {
            SettingsGroup("Transfer history cleanup", UniSyncIcons.Transfers) {
                Column(
                    modifier = Modifier.padding(vertical = 8.dp),
                    verticalArrangement = Arrangement.spacedBy(10.dp)
                ) {
                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(8.dp)
                    ) {
                        Text(
                            text = "Direct Circle transfers",
                            style = MaterialTheme.typography.titleSmall,
                            color = c.text.primary,
                            modifier = Modifier.weight(1f)
                        )
                        UniSyncPill(
                            text = "${transfers.activeCount} active",
                            style = if (transfers.activeCount > 0L) PillStyle.INFO else PillStyle.NEUTRAL,
                            uppercase = false
                        )
                        UniSyncPill(
                            text = "${transfers.finishedCount} finished",
                            style = PillStyle.NEUTRAL,
                            uppercase = false
                        )
                    }

                    Text(
                        text = "Completed: ${transfers.completedCount} · Declined: ${transfers.declinedCount} · Cancelled: ${transfers.cancelledCount} · Failed: ${transfers.failedCount}",
                        style = UniSyncCaption,
                        color = c.text.secondary
                    )

                    Text(
                        text = "Direct Circle transfers support any file size. Clearing finished history removes past transfer entries only — active transfers and saved files on your device are never deleted.",
                        style = MaterialTheme.typography.bodySmall,
                        color = c.text.secondary
                    )

                    OutlinedButton(
                        onClick = { activeDialog = StorageControlDialog.CLEAR_TRANSFERS },
                        enabled = transfers.finishedCount > 0L && !isBusy,
                        modifier = Modifier
                            .fillMaxWidth()
                            .heightIn(min = 48.dp)
                    ) {
                        Text(
                            if (busyAction == StorageControlBusyAction.CLEAR_TRANSFERS) "Clearing finished transfers…"
                            else "Clear Finished Transfers"
                        )
                    }
                }
            }
        }

        // 5. Pairing Security
        item(key = "pairing-security") {
            SettingsGroup("Pairing security", UniSyncIcons.LocalOnly) {
                Column(
                    modifier = Modifier.padding(vertical = 8.dp),
                    verticalArrangement = Arrangement.spacedBy(10.dp)
                ) {
                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(8.dp)
                    ) {
                        Text(
                            text = "Pairing attempt lockout",
                            style = MaterialTheme.typography.titleSmall,
                            color = c.text.primary,
                            modifier = Modifier.weight(1f)
                        )
                        UniSyncPill(
                            text = "${pairingLockout.maxFailedAttempts} max attempts",
                            style = PillStyle.NEUTRAL,
                            uppercase = false
                        )
                    }

                    Text(
                        text = "Pairing locks automatically after ${pairingLockout.maxFailedAttempts} failed PIN or QR attempts to protect your Circle.",
                        style = MaterialTheme.typography.bodySmall,
                        color = c.text.secondary
                    )

                    if (!pairingLockout.statusReadable) {
                        Text(
                            text = "Live lockout state is only reported when a pairing attempt fails. Resetting clears only this device's local failed-attempt counter and does not affect paired devices.",
                            style = UniSyncCaption,
                            color = c.text.tertiary
                        )
                    }

                    OutlinedButton(
                        onClick = { activeDialog = StorageControlDialog.RESET_LOCKOUT },
                        enabled = pairingLockout.resetSupported && !isBusy,
                        modifier = Modifier
                            .fillMaxWidth()
                            .heightIn(min = 48.dp)
                    ) {
                        Text(
                            if (busyAction == StorageControlBusyAction.RESET_LOCKOUT) "Resetting lockout…"
                            else "Reset Pairing Lockout"
                        )
                    }
                }
            }
        }
    }
}

@Composable
private fun StorageMetricRow(
    label: String,
    value: String,
    subtitle: String? = null
) {
    val c = UniSyncTheme.colors
    Row(
        modifier = Modifier.fillMaxWidth(),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(12.dp)
    ) {
        Column(modifier = Modifier.weight(1f)) {
            Text(text = label, style = MaterialTheme.typography.bodyMedium, color = c.text.primary)
            if (subtitle != null) {
                Text(text = subtitle, style = UniSyncCaption, color = c.text.tertiary)
            }
        }
        Text(
            text = value,
            style = UniSyncCaption,
            color = c.text.secondary,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis
        )
    }
}

@Composable
private fun CountStatChip(
    label: String,
    count: Long,
    icon: ImageVector? = null,
    accentTint: Boolean = false
) {
    val c = UniSyncTheme.colors
    val shape = RoundedCornerShape(10.dp)
    Column(
        modifier = Modifier
            .widthIn(min = 128.dp)
            .clip(shape)
            .background(if (accentTint) c.accent.subtleOnCanvas else c.surface.overlay)
            .border(1.dp, if (accentTint) c.accent.border else c.border.subtle, shape)
            .padding(horizontal = 10.dp, vertical = 8.dp),
        verticalArrangement = Arrangement.spacedBy(2.dp)
    ) {
        Row(
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(4.dp)
        ) {
            if (icon != null) {
                Icon(
                    imageVector = icon,
                    contentDescription = null,
                    tint = if (accentTint) c.accent.fg else c.text.tertiary,
                    modifier = Modifier.size(13.dp)
                )
            }
            Text(
                text = label,
                style = UniSyncCaption,
                color = if (accentTint) c.accent.fg else c.text.secondary
            )
        }
        Text(
            text = count.toString(),
            style = MaterialTheme.typography.titleSmall,
            color = c.text.primary
        )
    }
}

@Composable
private fun PolicyPresetChip(
    label: String,
    selected: Boolean,
    enabled: Boolean,
    onClick: () -> Unit
) {
    val c = UniSyncTheme.colors
    FilterChip(
        selected = selected,
        enabled = enabled,
        onClick = onClick,
        label = { Text(label, style = MaterialTheme.typography.labelLarge) },
        shape = RoundedCornerShape(8.dp),
        colors = FilterChipDefaults.filterChipColors(
            containerColor = c.surface.overlay,
            labelColor = c.text.secondary,
            iconColor = c.text.secondary,
            selectedContainerColor = c.accent.subtle,
            selectedLabelColor = c.accent.fg,
            selectedLeadingIconColor = c.accent.fg
        ),
        border = FilterChipDefaults.filterChipBorder(
            enabled = enabled,
            selected = selected,
            borderColor = c.border.default,
            selectedBorderColor = c.accent.border
        ),
        modifier = Modifier.heightIn(min = 48.dp)
    )
}

@Composable
private fun InlineNoticeBox(
    icon: ImageVector,
    text: String,
    fg: Color,
    bg: Color,
    border: Color
) {
    val shape = RoundedCornerShape(10.dp)
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .clip(shape)
            .background(bg)
            .border(1.dp, border, shape)
            .padding(horizontal = 12.dp, vertical = 10.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(8.dp)
    ) {
        Icon(
            imageVector = icon,
            contentDescription = null,
            tint = fg,
            modifier = Modifier.size(16.dp)
        )
        Text(
            text = text,
            style = MaterialTheme.typography.bodySmall,
            color = UniSyncTheme.colors.text.primary,
            modifier = Modifier.weight(1f)
        )
    }
}

@Composable
private fun UndoClearBanner(
    banner: PendingUndoBanner,
    remainingSeconds: Int,
    restoring: Boolean,
    enabled: Boolean,
    onUndo: () -> Unit
) {
    val c = UniSyncTheme.colors
    val shape = RoundedCornerShape(12.dp)
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .clip(shape)
            .background(c.accent.subtle)
            .border(1.dp, c.accent.border, shape)
            .padding(horizontal = 12.dp, vertical = 10.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(10.dp)
    ) {
        Column(
            modifier = Modifier.weight(1f),
            verticalArrangement = Arrangement.spacedBy(2.dp)
        ) {
            Text(
                text = "Cleared ${banner.clearedCount} unpinned ${if (banner.clearedCount == 1L) "clip" else "clips"}",
                style = MaterialTheme.typography.titleSmall,
                color = c.text.primary
            )
            Text(
                text = "${banner.preservedPinnedCount} pinned safe · Undo available for ${StorageControlsProtocol.formatCountdown(remainingSeconds)}",
                style = UniSyncCaption,
                color = c.text.secondary
            )
        }
        Button(
            onClick = onUndo,
            enabled = enabled,
            colors = ButtonDefaults.buttonColors(
                containerColor = c.accent.solid,
                contentColor = c.accent.onSolid
            ),
            modifier = Modifier.heightIn(min = 48.dp)
        ) {
            Text(if (restoring) "Restoring…" else "Undo")
        }
    }
}

@Composable
private fun StorageControlConfirmationDialog(
    dialog: StorageControlDialog,
    snapshot: StorageControlsSnapshot,
    localOnlyDeletes: Boolean,
    onDismiss: () -> Unit,
    onConfirm: () -> Unit
) {
    val c = UniSyncTheme.colors
    val title: String
    val body: String
    val confirmLabel: String
    val destructive: Boolean

    when (dialog) {
        StorageControlDialog.RUN_GC -> {
            title = "Run safe cleanup?"
            body = "This purges expired items, removes unreferenced blobs, trims evicted cache, and checkpoints the local database. Pinned, tagged, and offline-kept items are always protected."
            confirmLabel = "Run cleanup"
            destructive = false
        }

        StorageControlDialog.CLEAR_UNPINNED -> {
            title = "Clear unpinned history?"
            val syncScope = if (localOnlyDeletes) {
                "Local-only deletes is enabled, so other paired devices won't be affected."
            } else {
                "Deletes will sync across your paired Circle based on your Sync settings."
            }
            body = "This removes ${snapshot.storage.unpinnedItems} unpinned clip(s). ${snapshot.storage.pinnedItems} pinned clip(s) stay safe, and you can undo for 2 minutes. $syncScope"
            confirmLabel = "Clear unpinned"
            destructive = true
        }

        StorageControlDialog.CLEAR_TRANSFERS -> {
            title = "Clear finished transfers?"
            body = "This removes ${snapshot.transfers.finishedCount} finished transfer record(s) from the list. Active transfers (${snapshot.transfers.activeCount}) and saved files on this device are never deleted."
            confirmLabel = "Clear finished"
            destructive = false
        }

        StorageControlDialog.RESET_LOCKOUT -> {
            title = "Reset pairing lockout?"
            body = "This clears only the local failed PIN and QR attempt counter on this device so you can pair again. Paired devices in your Circle are not affected."
            confirmLabel = "Reset lockout"
            destructive = false
        }
    }

    AlertDialog(
        onDismissRequest = onDismiss,
        containerColor = c.surface.floating,
        titleContentColor = c.text.primary,
        textContentColor = c.text.secondary,
        shape = RoundedCornerShape(16.dp),
        title = { Text(title) },
        text = { Text(body) },
        confirmButton = {
            Button(
                onClick = onConfirm,
                colors = if (destructive) {
                    ButtonDefaults.buttonColors(
                        containerColor = c.status.danger.solid,
                        contentColor = c.status.danger.onSolid
                    )
                } else {
                    ButtonDefaults.buttonColors(
                        containerColor = c.accent.solid,
                        contentColor = c.accent.onSolid
                    )
                },
                modifier = Modifier.heightIn(min = 48.dp)
            ) {
                Text(confirmLabel)
            }
        },
        dismissButton = {
            TextButton(
                onClick = onDismiss,
                modifier = Modifier.heightIn(min = 48.dp)
            ) {
                Text("Cancel")
            }
        }
    )
}
