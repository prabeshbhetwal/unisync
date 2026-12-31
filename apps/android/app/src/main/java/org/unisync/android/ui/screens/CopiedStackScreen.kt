package org.unisync.android.ui.screens

import android.view.View
import androidx.compose.ui.platform.LocalView
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.ensureActive
import org.unisync.android.clipboard.ClipboardFiles
import org.unisync.android.clipboard.copyAttachments
import org.unisync.android.clipboard.writeTextClip
import org.unisync.android.ui.state.spokenSummary
import org.unisync.android.ui.theme.UniSyncPrefs
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.Redo
import androidx.compose.material.icons.automirrored.rounded.Undo
import androidx.compose.material.icons.rounded.KeyboardArrowDown
import androidx.compose.material.icons.rounded.KeyboardArrowUp
import androidx.compose.material.icons.rounded.Layers
import androidx.compose.material.icons.rounded.LockOpen
import androidx.compose.material.icons.rounded.Repeat
import androidx.compose.material.icons.rounded.SwapVert
import androidx.compose.material.icons.rounded.VerticalAlignTop
import androidx.compose.material3.BottomSheetDefaults
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.minimumInteractiveComponentSize
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableLongStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LifecycleEventEffect
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.collectLatest
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.json.JSONArray
import org.json.JSONObject
import org.unisync.android.nativebridge.PasteItem
import org.unisync.android.nativebridge.UniSyncBridge
import org.unisync.android.ui.components.ConfirmDialog
import org.unisync.android.ui.components.GlyphCircle
import org.unisync.android.ui.components.PillStyle
import org.unisync.android.ui.components.SectionLabel
import org.unisync.android.ui.components.SegmentedControl
import org.unisync.android.ui.components.SwitchRow
import org.unisync.android.ui.components.SettingsDivider
import org.unisync.android.ui.components.UniSyncCard
import org.unisync.android.ui.components.UniSyncFilterChips
import org.unisync.android.ui.components.UniSyncIconButton
import org.unisync.android.ui.components.UniSyncIcons
import org.unisync.android.ui.components.UniSyncPill
import org.unisync.android.ui.components.UniSyncSearchField
import org.unisync.android.ui.components.kindIcon
import org.unisync.android.ui.components.kindTint
import org.unisync.android.ui.state.ClipActions
import org.unisync.android.ui.state.ClipFilter
import org.unisync.android.ui.state.ClipKind
import org.unisync.android.ui.state.PendingDeletes
import org.unisync.android.ui.state.displayText
import org.unisync.android.ui.state.formatBytes
import org.unisync.android.ui.state.formatOtpCode
import org.unisync.android.ui.state.formatOtpCountdown
import org.unisync.android.ui.state.kind
import org.unisync.android.ui.state.middleTruncate
import org.unisync.android.ui.state.relativeTime
import org.unisync.android.ui.state.urlDomain
import org.unisync.android.ui.theme.UniSyncCaption
import org.unisync.android.ui.theme.UniSyncCode
import org.unisync.android.ui.theme.UniSyncMicroName
import org.unisync.android.ui.theme.UniSyncSpacing
import org.unisync.android.ui.theme.UniSyncTheme
import java.util.Locale
import java.util.concurrent.atomic.AtomicLong

/** Exact `stack.*` workspace operations matching `crates/unisync-ffi/src/workspace/stack.rs`. */
internal object StackOps {
    const val STATE = "stack.state"
    const val LOAD = "stack.load"
    const val ENQUEUE = "stack.enqueue"
    const val REMOVE = "stack.remove"
    const val REORDER = "stack.reorder"
    const val REVERSE = "stack.reverse"
    const val SET_MODE = "stack.set_mode"
    const val PASTE_NEXT = "stack.paste_next"
    const val PEEK = "stack.peek"
    const val VALIDATE = "stack.validate"
    const val ACK = "stack.ack"
    const val JOIN = "stack.join"
    const val UNDO = "stack.undo"
    const val REDO = "stack.redo"
    const val CLEAR = "stack.clear"
    const val LOCK = "stack.lock"
    const val PRUNE = "stack.prune"
}

internal enum class StackMode(val wireValue: String, val label: String, val shortLabel: String) {
    FIFO("fifo", "Paste queue", "Oldest first"),
    LIFO("lifo", "Newest first", "Newest first");

    companion object {
        fun fromWire(raw: String?): StackMode = when (raw?.trim()?.lowercase(Locale.ROOT)) {
            "lifo" -> LIFO
            else -> FIFO
        }
    }
}

internal enum class StackReorderDirection(val wireValue: String) {
    UP("up"),
    DOWN("down"),
    TOP("top"),
    BOTTOM("bottom"),
    NEXT("next")
}

internal enum class StackEnqueueAction(val wireValue: String) {
    ENQUEUED("enqueued"),
    DEQUEUED("dequeued"),
    ALREADY_QUEUED("already_queued"),
    REJECTED_MISSING("rejected_missing"),
    REJECTED_EXPIRED_OTP("rejected_expired_otp"),
    REJECTED_WORK_SAFE("rejected_work_safe"),
    UNKNOWN("unknown");

    companion object {
        fun fromWire(raw: String?): StackEnqueueAction {
            val clean = raw?.trim()?.lowercase(Locale.ROOT) ?: return UNKNOWN
            return entries.firstOrNull { it.wireValue == clean } ?: UNKNOWN
        }
    }
}

/**
 * Ephemeral, ID-only reference to a queued stack item.
 * Holds ONLY session-scoped IDs and structural flags — never clip content.
 */
internal data class StackEntryRef(
    val entryId: String,
    val clipId: String,
    val position: Int,
    val isNext: Boolean,
    val enqueuedAtMs: Long,
    val available: Boolean,
    val stale: Boolean,
    val workSafeHidden: Boolean,
) {
    fun belongsToSession(sessionId: String): Boolean =
        sessionId.isNotBlank() && entryId.startsWith("$sessionId:")
}

/**
 * Transient, on-demand display metadata resolved from the live engine response for rendering.
 * Never persisted to disk, SharedPreferences, or SavedInstanceState; scrubbed immediately on lock/clear.
 */
internal data class StackItemMeta(
    val entryId: String,
    val clipId: String,
    val primaryType: String,
    val previewText: String,
    val fileName: String?,
    val originDeviceName: String,
    val sourceAppName: String?,
    val isCodeSnippet: Boolean,
    val codeLanguage: String?,
    val isPinned: Boolean,
    val isOtp: Boolean,
    val isExpired: Boolean,
    val expiresAtMs: Long?,
    val totalSizeBytes: Long,
) {
    fun clipKind(): ClipKind {
        if (isOtp) return ClipKind.OTP
        val type = primaryType.lowercase(Locale.ROOT)
        return when {
            type.contains("image") -> ClipKind.IMAGE
            type.contains("file") || type.contains("folder") -> ClipKind.FILE
            type.contains("color") -> ClipKind.COLOR
            type.contains("html") || type.contains("rtf") || type.contains("rich") -> ClipKind.RICH
            isCodeSnippet -> ClipKind.CODE
            type.contains("url") || type.contains("link") -> ClipKind.URL
            else -> ClipKind.TEXT
        }
    }
}

internal data class ParsedStackItem(
    val ref: StackEntryRef,
    val meta: StackItemMeta,
)

/**
 * Core stack session state containing strictly ephemeral session/entry IDs and queue controls.
 * Stores ZERO clip text or payload content.
 */
internal data class StackSessionState(
    val sessionId: String = "",
    val armed: Boolean = false,
    val locked: Boolean = false,
    val lockReason: String? = null,
    val workSafe: Boolean = false,
    val mode: StackMode = StackMode.FIFO,
    val keepItems: Boolean = false,
    val count: Int = 0,
    val cursorIndex: Int = 0,
    val stagedCount: Int = 0,
    val staleCount: Int = 0,
    val entries: List<StackEntryRef> = emptyList(),
    val nextEntry: StackEntryRef? = null,
    val lastStagedEntry: StackEntryRef? = null,
    val lastStagedAtMs: Long? = null,
    val canUndo: Boolean = false,
    val canRedo: Boolean = false,
    val undoDepth: Int = 0,
    val redoDepth: Int = 0,
    val undoLabel: String? = null,
) {
    fun redactedLocked(reason: String? = lockReason): StackSessionState = copy(
        armed = false,
        locked = true,
        lockReason = reason ?: lockReason,
        count = 0,
        cursorIndex = 0,
        stagedCount = 0,
        staleCount = 0,
        entries = emptyList(),
        nextEntry = null,
        lastStagedEntry = null,
        lastStagedAtMs = null,
        canUndo = false,
        canRedo = false,
        undoDepth = 0,
        redoDepth = 0,
        undoLabel = null,
    )
}

internal data class ParsedStackEnvelope(
    val state: StackSessionState,
    val liveMetaByEntryId: Map<String, StackItemMeta>,
)

internal data class StackLoadResult(
    val envelope: ParsedStackEnvelope,
    val loaded: Int,
    val skippedDuplicates: Int,
    val rejectedMissing: Int,
    val rejectedExpiredOtps: Int,
    val rejectedWorkSafe: Int,
)

internal data class StackEnqueueResult(
    val envelope: ParsedStackEnvelope,
    val action: StackEnqueueAction,
    val entryId: String?,
)

internal data class StackRemoveResult(
    val envelope: ParsedStackEnvelope,
    val removed: Boolean,
)

internal data class StackReorderResult(
    val envelope: ParsedStackEnvelope,
    val moved: Boolean,
)

internal data class StackReverseResult(
    val envelope: ParsedStackEnvelope,
    val reversed: Boolean,
)

internal data class StackPasteNextResult(
    val envelope: ParsedStackEnvelope,
    val staged: ParsedStackItem?,
    val plainTextOnly: Boolean,
    val skippedExpiredOtps: Int,
    val skippedStale: Int,
    val skippedWorkSafe: Int,
    val autoDisarmed: Boolean,
    val wrapped: Boolean,
)

internal data class StackPeekResult(
    val envelope: ParsedStackEnvelope,
    val nextItem: ParsedStackItem?,
)

internal data class StackJoinResult(
    val envelope: ParsedStackEnvelope,
    val joinedText: String,
    val joinedCount: Int,
    val orderedClipIds: List<String>,
    val skippedExpiredOtps: Int,
    val skippedStale: Int,
    val skippedNonText: Int,
    val skippedWorkSafe: Int,
)

internal data class StackUndoResult(
    val envelope: ParsedStackEnvelope,
    val undone: Boolean,
    val action: String?,
)

internal data class StackRedoResult(
    val envelope: ParsedStackEnvelope,
    val redone: Boolean,
    val action: String?,
)

internal data class StackClearResult(
    val envelope: ParsedStackEnvelope,
    val clearedCount: Int,
)

internal data class StackPruneResult(
    val envelope: ParsedStackEnvelope,
    val prunedStale: Int,
    val prunedExpiredOtps: Int,
)

internal fun normalizeClipIds(ids: List<String>): List<String> =
    ids.map { it.trim() }.filter { it.isNotEmpty() }.distinctBy { it.lowercase(Locale.ROOT) }

internal fun friendlyUndoLabel(label: String?): String = when (label?.trim()?.lowercase(Locale.ROOT)) {
    "enqueue" -> "add"
    "load" -> "load"
    "remove" -> "remove"
    "reorder" -> "reorder"
    "reverse" -> "reverse"
    "set_mode" -> "mode"
    "paste_next" -> "stage"
    "clear" -> "clear"
    "join" -> "join"
    "prune" -> "prune"
    else -> "change"
}

/** Exact JSON request encoder and response decoder for the shared `stack.*` contract. */
internal object CopiedStackCodec {
    fun encodeStateArgs(pruneStale: Boolean = false): JSONObject =
        JSONObject().put("prune_stale", pruneStale)

    fun encodeLoadArgs(
        clipIds: List<String>,
        mode: StackMode? = null,
        replace: Boolean = true,
    ): JSONObject = JSONObject().apply {
        put("clip_ids", JSONArray(normalizeClipIds(clipIds)))
        if (mode != null) put("mode", mode.wireValue)
        put("replace", replace)
    }

    fun encodeEnqueueArgs(clipId: String, toggle: Boolean = false): JSONObject =
        JSONObject()
            .put("clip_id", clipId.trim())
            .put("toggle", toggle)

    fun encodeRemoveArgs(entryId: String? = null, clipId: String? = null): JSONObject {
        val cleanEntry = entryId?.trim()?.takeIf { it.isNotEmpty() }
        val cleanClip = clipId?.trim()?.takeIf { it.isNotEmpty() }
        require(cleanEntry != null || cleanClip != null) { "remove requires entry_id or clip_id" }
        return JSONObject().apply {
            if (cleanEntry != null) put("entry_id", cleanEntry)
            if (cleanClip != null) put("clip_id", cleanClip)
        }
    }

    fun encodeReorderDirectionArgs(
        direction: StackReorderDirection,
        entryId: String? = null,
        clipId: String? = null,
    ): JSONObject {
        val cleanEntry = entryId?.trim()?.takeIf { it.isNotEmpty() }
        val cleanClip = clipId?.trim()?.takeIf { it.isNotEmpty() }
        require(cleanEntry != null || cleanClip != null) { "reorder requires entry_id or clip_id" }
        return JSONObject().apply {
            if (cleanEntry != null) put("entry_id", cleanEntry)
            if (cleanClip != null) put("clip_id", cleanClip)
            put("direction", direction.wireValue)
        }
    }

    fun encodeReorderToIndexArgs(
        toIndex: Int,
        entryId: String? = null,
        clipId: String? = null,
    ): JSONObject {
        val cleanEntry = entryId?.trim()?.takeIf { it.isNotEmpty() }
        val cleanClip = clipId?.trim()?.takeIf { it.isNotEmpty() }
        require(cleanEntry != null || cleanClip != null) { "reorder requires entry_id or clip_id" }
        return JSONObject().apply {
            if (cleanEntry != null) put("entry_id", cleanEntry)
            if (cleanClip != null) put("clip_id", cleanClip)
            put("to_index", toIndex)
        }
    }

    fun encodeReorderIndicesArgs(fromIndex: Int, toIndex: Int): JSONObject =
        JSONObject()
            .put("from_index", fromIndex)
            .put("to_index", toIndex)

    fun encodeReverseArgs(): JSONObject = JSONObject()

    fun encodeSetModeArgs(
        mode: StackMode? = null,
        flipMode: Boolean? = null,
        keepItems: Boolean? = null,
        armed: Boolean? = null,
    ): JSONObject = JSONObject().apply {
        if (mode != null) put("mode", mode.wireValue)
        if (flipMode != null) put("flip_mode", flipMode)
        if (keepItems != null) put("keep_items", keepItems)
        if (armed != null) put("armed", armed)
    }

    fun encodePasteNextArgs(
        plainTextOnly: Boolean = false,
        entryId: String? = null,
    ): JSONObject = JSONObject().apply {
        put("plain_text_only", plainTextOnly)
        if (entryId != null) put("entry_id", entryId)
    }

    fun encodePeekArgs(): JSONObject = JSONObject()

    fun encodeJoinArgs(separator: String = "\n", clear: Boolean = true): JSONObject =
        JSONObject()
            .put("separator", separator)
            .put("clear", clear)

    fun encodeUndoArgs(): JSONObject = JSONObject()

    fun encodeRedoArgs(): JSONObject = JSONObject()

    fun encodeClearArgs(resetSession: Boolean = false): JSONObject =
        JSONObject().put("reset_session", resetSession)

    fun encodeLockArgs(
        locked: Boolean = true,
        clear: Boolean = false,
        reason: String? = null,
    ): JSONObject = JSONObject().apply {
        put("locked", locked)
        put("clear", clear)
        if (reason != null) put("reason", reason)
    }

    fun encodePruneArgs(): JSONObject = JSONObject()

    /**
     * Accepts direct unwrapped workspace payloads (`{"state": ...}`) and also defensively
     * unwraps `{ok, data, error}` envelopes if ever forwarded raw.
     */
    fun unwrapPayload(raw: JSONObject): JSONObject {
        if (raw.has("ok") && !raw.has("state")) {
            if (!raw.optBoolean("ok", true)) {
                val err = raw.optCleanString("error") ?: "Workspace operation failed"
                throw IllegalStateException(err)
            }
            raw.optJSONObject("data")?.let { return it }
        }
        return raw
    }

    fun parseStackItem(obj: JSONObject): ParsedStackItem {
        val entryId = obj.optString("entry_id", "")
        val clipId = obj.optString("clip_id", "")
        val available = obj.optBoolean("available", true)
        val stale = obj.optBoolean("stale", false)
        val workSafeHidden = obj.optBoolean("work_safe_hidden", false)
        val ref = StackEntryRef(
            entryId = entryId,
            clipId = clipId,
            position = obj.optInt("position", 0),
            isNext = obj.optBoolean("is_next", false),
            enqueuedAtMs = obj.optLong("enqueued_at_ms", 0L),
            available = available,
            stale = stale,
            workSafeHidden = workSafeHidden,
        )
        val safePreview = if (stale || workSafeHidden) "" else obj.optString("preview_text", "")
        val meta = StackItemMeta(
            entryId = entryId,
            clipId = clipId,
            primaryType = obj.optString("primary_type", "Unknown"),
            previewText = safePreview,
            fileName = if (stale || workSafeHidden) null else obj.optCleanString("file_name"),
            originDeviceName = obj.optString("origin_device_name", ""),
            sourceAppName = obj.optCleanString("source_app_name"),
            isCodeSnippet = obj.optBoolean("is_code_snippet", false),
            codeLanguage = obj.optCleanString("code_language"),
            isPinned = obj.optBoolean("is_pinned", false),
            isOtp = obj.optBoolean("is_otp", false),
            isExpired = obj.optBoolean("is_expired", false),
            expiresAtMs = obj.optNullableLong("expires_at_ms"),
            totalSizeBytes = obj.optLong("total_size_bytes", 0L),
        )
        return ParsedStackItem(ref = ref, meta = meta)
    }

    fun parseStateEnvelope(stateObj: JSONObject): ParsedStackEnvelope {
        val locked = stateObj.optBoolean("locked", false)
        val lockReason = stateObj.optCleanString("lock_reason")
        val sessionId = stateObj.optString("session_id", "")
        val mode = StackMode.fromWire(stateObj.optCleanString("mode"))
        val keepItems = stateObj.optBoolean("keep_items", false)
        val armed = stateObj.optBoolean("armed", false)
        val workSafe = stateObj.optBoolean("work_safe", false)

        if (locked) {
            return ParsedStackEnvelope(
                state = StackSessionState(
                    sessionId = sessionId,
                    armed = false,
                    locked = true,
                    lockReason = lockReason,
                    workSafe = workSafe,
                    mode = mode,
                    keepItems = keepItems,
                ),
                liveMetaByEntryId = emptyMap(),
            )
        }

        val metaMap = LinkedHashMap<String, StackItemMeta>()
        val itemsArr = stateObj.optJSONArray("items") ?: JSONArray()
        val entries = buildList(itemsArr.length()) {
            for (idx in 0 until itemsArr.length()) {
                val itemObj = itemsArr.optJSONObject(idx) ?: continue
                val parsed = parseStackItem(itemObj)
                add(parsed.ref)
                if (parsed.ref.entryId.isNotEmpty()) {
                    metaMap[parsed.ref.entryId] = parsed.meta
                }
            }
        }

        val nextParsed = stateObj.optNonNullObject("next_item")?.let { parseStackItem(it) }
        if (nextParsed != null && nextParsed.ref.entryId.isNotEmpty()) {
            metaMap.putIfAbsent(nextParsed.ref.entryId, nextParsed.meta)
        }

        val lastStagedParsed = stateObj.optNonNullObject("last_staged")?.let { parseStackItem(it) }
        if (lastStagedParsed != null && lastStagedParsed.ref.entryId.isNotEmpty()) {
            metaMap[lastStagedParsed.ref.entryId] = lastStagedParsed.meta
        }

        val state = StackSessionState(
            sessionId = sessionId,
            armed = armed,
            locked = false,
            lockReason = lockReason,
            workSafe = workSafe,
            mode = mode,
            keepItems = keepItems,
            count = stateObj.optInt("count", entries.size),
            cursorIndex = stateObj.optInt("cursor_index", 0),
            stagedCount = stateObj.optInt("staged_count", 0),
            staleCount = stateObj.optInt("stale_count", 0),
            entries = entries,
            nextEntry = nextParsed?.ref,
            lastStagedEntry = lastStagedParsed?.ref,
            lastStagedAtMs = stateObj.optNullableLong("last_staged_at_ms"),
            canUndo = stateObj.optBoolean("can_undo", false),
            canRedo = stateObj.optBoolean("can_redo", false),
            undoDepth = stateObj.optInt("undo_depth", 0),
            redoDepth = stateObj.optInt("redo_depth", 0),
            undoLabel = stateObj.optCleanString("undo_label"),
        )
        return ParsedStackEnvelope(state = state, liveMetaByEntryId = metaMap)
    }

    private fun requireStateEnvelope(payload: JSONObject): ParsedStackEnvelope {
        val stateObj = payload.optNonNullObject("state")
            ?: throw IllegalStateException("Missing 'state' object in stack workspace response")
        return parseStateEnvelope(stateObj)
    }

    fun parseStateResponse(raw: JSONObject): ParsedStackEnvelope =
        requireStateEnvelope(unwrapPayload(raw))

    fun parseLoadResponse(raw: JSONObject): StackLoadResult {
        val p = unwrapPayload(raw)
        return StackLoadResult(
            envelope = requireStateEnvelope(p),
            loaded = p.optInt("loaded", 0),
            skippedDuplicates = p.optInt("skipped_duplicates", 0),
            rejectedMissing = p.optInt("rejected_missing", 0),
            rejectedExpiredOtps = p.optInt("rejected_expired_otps", 0),
            rejectedWorkSafe = p.optInt("rejected_work_safe", 0),
        )
    }

    fun parseEnqueueResponse(raw: JSONObject): StackEnqueueResult {
        val p = unwrapPayload(raw)
        return StackEnqueueResult(
            envelope = requireStateEnvelope(p),
            action = StackEnqueueAction.fromWire(p.optCleanString("action")),
            entryId = p.optCleanString("entry_id"),
        )
    }

    fun parseRemoveResponse(raw: JSONObject): StackRemoveResult {
        val p = unwrapPayload(raw)
        return StackRemoveResult(
            envelope = requireStateEnvelope(p),
            removed = p.optBoolean("removed", false),
        )
    }

    fun parseReorderResponse(raw: JSONObject): StackReorderResult {
        val p = unwrapPayload(raw)
        return StackReorderResult(
            envelope = requireStateEnvelope(p),
            moved = p.optBoolean("moved", false),
        )
    }

    fun parseReverseResponse(raw: JSONObject): StackReverseResult {
        val p = unwrapPayload(raw)
        return StackReverseResult(
            envelope = requireStateEnvelope(p),
            reversed = p.optBoolean("reversed", false),
        )
    }

    fun parsePasteNextResponse(raw: JSONObject): StackPasteNextResult {
        val p = unwrapPayload(raw)
        val envelope = requireStateEnvelope(p)
        val staged = if (envelope.state.locked) {
            null
        } else {
            p.optNonNullObject("staged")?.let { parseStackItem(it) }
        }
        return StackPasteNextResult(
            envelope = envelope,
            staged = staged,
            plainTextOnly = p.optBoolean("plain_text_only", false),
            skippedExpiredOtps = p.optInt("skipped_expired_otps", 0),
            skippedStale = p.optInt("skipped_stale", 0),
            skippedWorkSafe = p.optInt("skipped_work_safe", 0),
            autoDisarmed = p.optBoolean("auto_disarmed", false),
            wrapped = p.optBoolean("wrapped", false),
        )
    }

    fun parsePeekResponse(raw: JSONObject): StackPeekResult {
        val p = unwrapPayload(raw)
        val envelope = requireStateEnvelope(p)
        val nextItem = if (envelope.state.locked) {
            null
        } else {
            p.optNonNullObject("next_item")?.let { parseStackItem(it) }
        }
        return StackPeekResult(envelope = envelope, nextItem = nextItem)
    }

    fun parseJoinResponse(raw: JSONObject): StackJoinResult {
        val p = unwrapPayload(raw)
        val envelope = requireStateEnvelope(p)
        val idsArr = p.optJSONArray("ordered_clip_ids") ?: JSONArray()
        val orderedIds = buildList(idsArr.length()) {
            for (idx in 0 until idsArr.length()) {
                idsArr.optString(idx)?.trim()?.takeIf { it.isNotEmpty() && it != "null" }?.let(::add)
            }
        }
        return StackJoinResult(
            envelope = envelope,
            joinedText = if (envelope.state.locked) "" else p.optString("joined_text", ""),
            joinedCount = if (envelope.state.locked) 0 else p.optInt("joined_count", 0),
            orderedClipIds = if (envelope.state.locked) emptyList() else orderedIds,
            skippedExpiredOtps = p.optInt("skipped_expired_otps", 0),
            skippedStale = p.optInt("skipped_stale", 0),
            skippedNonText = p.optInt("skipped_non_text", 0),
            skippedWorkSafe = p.optInt("skipped_work_safe", 0),
        )
    }

    fun parseUndoResponse(raw: JSONObject): StackUndoResult {
        val p = unwrapPayload(raw)
        return StackUndoResult(
            envelope = requireStateEnvelope(p),
            undone = p.optBoolean("undone", false),
            action = p.optCleanString("action"),
        )
    }

    fun parseRedoResponse(raw: JSONObject): StackRedoResult {
        val p = unwrapPayload(raw)
        return StackRedoResult(
            envelope = requireStateEnvelope(p),
            redone = p.optBoolean("redone", false),
            action = p.optCleanString("action"),
        )
    }

    fun parseClearResponse(raw: JSONObject): StackClearResult {
        val p = unwrapPayload(raw)
        return StackClearResult(
            envelope = requireStateEnvelope(p),
            clearedCount = p.optInt("cleared_count", 0),
        )
    }

    fun parsePruneResponse(raw: JSONObject): StackPruneResult {
        val p = unwrapPayload(raw)
        return StackPruneResult(
            envelope = requireStateEnvelope(p),
            prunedStale = p.optInt("pruned_stale", 0),
            prunedExpiredOtps = p.optInt("pruned_expired_otps", 0),
        )
    }

    fun isLockedError(error: Throwable): Boolean {
        val msg = error.message?.lowercase(Locale.ROOT) ?: return false
        return msg.contains("stack_locked")
    }

    fun extractLockedReason(error: Throwable): String? {
        val msg = error.message?.trim() ?: return null
        val idx = msg.indexOf("stack_locked", ignoreCase = true)
        if (idx < 0) return null
        return msg.substring(idx + "stack_locked".length)
            .trimStart(':', ' ')
            .takeIf { it.isNotEmpty() }
    }

    fun friendlyErrorMessage(error: Throwable): String {
        val raw = error.message?.trim().orEmpty()
        if (raw.isEmpty()) return "Couldn't complete stack operation."
        val colon = raw.indexOf(':')
        if (colon in 1..24) {
            val prefix = raw.substring(0, colon).trim()
            if (prefix.all { it.isLowerCase() || it == '_' }) {
                val detail = raw.substring(colon + 1).trim()
                if (detail.isNotEmpty()) return detail
            }
        }
        return raw
    }

    private fun JSONObject.optCleanString(key: String): String? =
        if (has(key) && !isNull(key)) {
            optString(key).takeIf { it.isNotEmpty() && it != "null" }
        } else {
            null
        }

    private fun JSONObject.optNullableLong(key: String): Long? =
        if (has(key) && !isNull(key)) optLong(key) else null

    private fun JSONObject.optNonNullObject(key: String): JSONObject? =
        if (has(key) && !isNull(key)) optJSONObject(key) else null
}

/** Injectable workspace bridge transport (production calls `UniSyncBridge.workspace` on `Dispatchers.IO`). */
internal interface CopiedStackTransport {
    suspend fun call(operation: String, args: JSONObject = JSONObject()): JSONObject
}

internal object BridgeCopiedStackTransport : CopiedStackTransport {
    override suspend fun call(operation: String, args: JSONObject): JSONObject =
        withContext(Dispatchers.IO) {
            UniSyncBridge.workspace(operation, args)
        }
}

/** Injectable clipboard staging sink so unit tests never touch the real system clipboard. */
internal interface StackClipboardSink {
    suspend fun stageItem(
        record: JSONObject,
        plainTextOnly: Boolean,
        isOtp: Boolean,
        beforeWrite: suspend () -> Unit,
    )
    fun copyJoinedText(text: String, clipIds: List<String>)
    fun feedbackConfirm()
    fun feedbackReject()
    fun notify(message: String)
}

internal class ClipActionsStackSink(
    private val actions: ClipActions,
    private val view: View,
) : StackClipboardSink {
    private fun requireForeground() {
        check(view.isAttachedToWindow && view.hasWindowFocus())
    }

    override suspend fun stageItem(
        record: JSONObject,
        plainTextOnly: Boolean,
        isOtp: Boolean,
        beforeWrite: suspend () -> Unit,
    ) {
        val item = UniSyncBridge.parsePasteItem(record)
        check(isOtp == item.isOtp && !item.isExpired())
        val context = view.context
        suspend fun validate() {
            beforeWrite()
            requireForeground()
            check(!item.isExpired() && item.id !in PendingDeletes.pending.value)
        }
        when {
            item.isOtp -> {
                val code = checkNotNull(item.otpInfo?.normalizedCode?.takeIf { it.isNotBlank() })
                validate()
                context.writeTextClip("UniSync Code", code, sensitive = true)
            }
            item.isAttachment -> {
                val files = ClipboardFiles.get(context, item)
                check(files.isNotEmpty())
                validate()
                context.copyAttachments(files)
            }
            else -> {
                val content = withContext(Dispatchers.IO) { checkNotNull(UniSyncBridge.itemText(item.id)) }
                val text = checkNotNull(content.text ?: content.html)
                check(text.isNotEmpty())
                validate()
                context.writeTextClip("UniSync", text, if (plainTextOnly) null else content.html)
            }
        }
    }

    override fun copyJoinedText(text: String, clipIds: List<String>) {
        requireForeground()
        check(clipIds.none { it in PendingDeletes.pending.value })
        view.context.writeTextClip("UniSync", text)
    }

    override fun feedbackConfirm() = actions.confirmFeedback()

    override fun feedbackReject() = actions.rejectFeedback()

    override fun notify(message: String) = actions.message(message)
}

/** Picker results are for display only. Staging always requests a live record. */
internal interface StackHistorySource {
    suspend fun searchHistory(query: String, limit: Int): List<PasteItem>
}

internal object BridgeStackHistorySource : StackHistorySource {
    override suspend fun searchHistory(query: String, limit: Int): List<PasteItem> =
        withContext(Dispatchers.IO) {
            runCatching { UniSyncBridge.searchItems(query, false, limit) }.getOrDefault(emptyList())
        }
}

internal data class CopiedStackUiState(
    val loading: Boolean = true,
    val busy: Boolean = false,
    val session: StackSessionState = StackSessionState(),
    val error: String? = null,
    val plainTextOnly: Boolean = false,
    val pickerOpen: Boolean = false,
    val pickerLoading: Boolean = false,
    val pickerQuery: String = "",
    val pickerFilter: ClipFilter = ClipFilter.ALL,
    val pickerPinnedOnly: Boolean = false,
)

/**
 * Lock-safe, in-memory controller for Copied Stack.
 *
 * - Never holds locks across suspending calls; uses a monotonic generation counter so stale
 *   responses arriving after a `lock` or `clear` cannot repopulate sensitive metadata.
 * - Keeps core [StackSessionState] strictly ID-only; transient display metadata in [liveMeta]
 *   and picker clips in [historyClips] are cleared immediately on lock, clear, or screen disposal.
 */
internal class CopiedStackController(
    private val transport: CopiedStackTransport,
    private val clipboardSink: StackClipboardSink,
    private val historySource: StackHistorySource,
) {
    private val _uiState = MutableStateFlow(CopiedStackUiState())
    val uiState: StateFlow<CopiedStackUiState> = _uiState.asStateFlow()

    private val _liveMeta = MutableStateFlow<Map<String, StackItemMeta>>(emptyMap())
    val liveMeta: StateFlow<Map<String, StackItemMeta>> = _liveMeta.asStateFlow()

    private val _historyClips = MutableStateFlow<List<PasteItem>>(emptyList())
    val historyClips: StateFlow<List<PasteItem>> = _historyClips.asStateFlow()

    private val securityEpoch = AtomicLong(0L)
    private val mutationSeq = AtomicLong(0L)
    private val readSeq = AtomicLong(0L)
    private val searchSeq = AtomicLong(0L)
    private val seededInitialIds = LinkedHashSet<String>()
    private val pendingInitialSeed = LinkedHashSet<String>()

    // Keep the request until a current read returns. If a mutation overtakes a
    // running read, its completion must still refresh the stack and open picker.
    private data class StateRead(val id: Long, val pruneStale: Boolean)
    private var pendingRead: StateRead? = null

    fun clearError() {
        _uiState.update { it.copy(error = null) }
    }

    fun setPlainTextOnly(enabled: Boolean) {
        _uiState.update { it.copy(plainTextOnly = enabled) }
    }

    suspend fun updatePickerFilter(filter: ClipFilter) {
        _uiState.update { it.copy(pickerFilter = filter) }
        if (_uiState.value.pickerOpen) updatePickerQuery(_uiState.value.pickerQuery)
    }

    suspend fun togglePickerPinned() {
        _uiState.update { it.copy(pickerPinnedOnly = !it.pickerPinnedOnly) }
        if (_uiState.value.pickerOpen) updatePickerQuery(_uiState.value.pickerQuery)
    }

    fun closePicker() {
        searchSeq.incrementAndGet()
        _historyClips.value = emptyList()
        _uiState.update { it.copy(pickerOpen = false, pickerLoading = false, pickerQuery = "") }
    }

    /** Immediately scrubs all transient clip previews and picker caches from memory. */
    fun clearSensitiveInMemoryState() {
        securityEpoch.incrementAndGet()
        mutationSeq.incrementAndGet()
        pendingRead = null
        _liveMeta.value = emptyMap()
        _historyClips.value = emptyList()
        _uiState.update {
            it.copy(
                session = StackSessionState(),
                loading = true,
                busy = false,
                pickerOpen = false,
                pickerLoading = false,
                pickerQuery = "",
                error = null,
            )
        }
    }

    suspend fun initialize(initialIds: List<String> = emptyList()) {
        val normalized = normalizeClipIds(initialIds)
        val unseeded = normalized.filter { id ->
            val key = id.lowercase(Locale.ROOT)
            key !in seededInitialIds && key !in pendingInitialSeed
        }
        val unseededKeys = unseeded.map { it.lowercase(Locale.ROOT) }
        val epoch = securityEpoch.get()
        val seq = mutationSeq.incrementAndGet()
        _uiState.update { it.copy(loading = true, busy = true, error = null) }
        try {
            val stateRaw = transport.call(StackOps.STATE, CopiedStackCodec.encodeStateArgs(pruneStale = false))
            val envelope = CopiedStackCodec.parseStateResponse(stateRaw)
            if (!applyMutationEnvelopeIfCurrent(epoch, seq, envelope)) return

            if (envelope.state.locked) return

            if (unseeded.isNotEmpty()) {
                pendingInitialSeed.addAll(unseededKeys)
                try {
                    val loadRaw = transport.call(
                        StackOps.LOAD,
                        CopiedStackCodec.encodeLoadArgs(clipIds = unseeded, mode = null, replace = false),
                    )
                    val loadRes = CopiedStackCodec.parseLoadResponse(loadRaw)
                    seededInitialIds.addAll(unseededKeys)
                    if (!applyMutationEnvelopeIfCurrent(epoch, seq, loadRes.envelope)) return
                    notifyLoadSummary(loadRes)
                } finally {
                    pendingInitialSeed.removeAll(unseededKeys.toSet())
                }
            }
        } catch (e: CancellationException) {
            throw e
        } catch (e: Throwable) {
            handleError(epoch, seq, e)
        } finally {
            finishMutation(epoch, seq)
        }
    }

    // A bridge change can be caused by the current operation (for example, a
    // blob download or stack.ack). Invalidate previews without cancelling the
    // mutation, losing the initial selection, or interfering with its ticket.
    suspend fun refresh(pruneStale: Boolean = false) {
        pendingRead = StateRead(readSeq.incrementAndGet(), pruneStale || pendingRead?.pruneStale == true)
        searchSeq.incrementAndGet()
        _liveMeta.value = emptyMap()
        _historyClips.value = emptyList()
        _uiState.update { it.copy(pickerLoading = it.pickerOpen) }
        if (!_uiState.value.busy) readPendingState()
    }

    private suspend fun finishMutation(epoch: Long, seq: Long) {
        if (securityEpoch.get() != epoch || mutationSeq.get() != seq) return
        _uiState.update { it.copy(busy = false, loading = false) }
        readPendingState(keepError = _uiState.value.error)
    }

    private suspend fun readPendingState(keepError: String? = null) {
        val read = pendingRead ?: return
        val epoch = securityEpoch.get()
        val seqSnapshot = mutationSeq.get()
        try {
            val raw = transport.call(StackOps.STATE, CopiedStackCodec.encodeStateArgs(pruneStale = read.pruneStale))
            if (!isCurrentRead(epoch, seqSnapshot, read.id)) return
            val envelope = CopiedStackCodec.parseStateResponse(raw)
            pendingRead = null
            applyEnvelope(envelope)
            _uiState.update { it.copy(loading = false, error = if (envelope.state.locked) null else keepError) }
            if (!envelope.state.locked && _uiState.value.pickerOpen) {
                refreshHistoryCache(epoch, query = _uiState.value.pickerQuery)
            }
        } catch (e: CancellationException) {
            throw e
        } catch (e: Throwable) {
            if (isCurrentRead(epoch, seqSnapshot, read.id)) {
                pendingRead = null
                _liveMeta.value = emptyMap()
                closePicker()
                _uiState.update { it.copy(loading = false) }
                handleError(epoch, seqSnapshot, e)
            }
        }
    }

    suspend fun openPicker() {
        if (_uiState.value.session.locked) {
            clipboardSink.feedbackReject()
            return
        }
        val epoch = securityEpoch.get()
        _uiState.update { it.copy(pickerOpen = true, pickerLoading = true) }
        refreshHistoryCache(epoch, query = _uiState.value.pickerQuery)
    }

    suspend fun updatePickerQuery(query: String) {
        if (_uiState.value.session.locked) return
        val epoch = securityEpoch.get()
        _uiState.update { it.copy(pickerQuery = query, pickerLoading = true) }
        refreshHistoryCache(epoch, query = query)
    }

    suspend fun pasteNext(entryId: String? = null) {
        if (_uiState.value.busy) return
        if (_uiState.value.session.locked) {
            scrubLockedState(_uiState.value.session.lockReason)
            clipboardSink.feedbackReject()
            return
        }
        val epoch = securityEpoch.get()
        val seq = mutationSeq.incrementAndGet()
        val plainTextOnly = _uiState.value.plainTextOnly
        _uiState.update { it.copy(busy = true, error = null) }
        try {
            val raw = transport.call(
                StackOps.PASTE_NEXT,
                CopiedStackCodec.encodePasteNextArgs(
                    plainTextOnly = plainTextOnly,
                    entryId = entryId,
                ),
            )
            val result = CopiedStackCodec.parsePasteNextResponse(raw)
            if (!applyMutationEnvelopeIfCurrent(epoch, seq, result.envelope)) return

            val staged = result.staged
            if (staged != null && !result.envelope.state.locked) {
                val payload = CopiedStackCodec.unwrapPayload(raw)
                val record = payload.getJSONObject("record")
                check(staged.ref.available && !staged.ref.workSafeHidden && !staged.ref.stale)
                check(staged.ref.clipId == record.getString("id") && !staged.meta.isExpired)
                val ticket = payload.getString("ticket")
                clipboardSink.stageItem(record, result.plainTextOnly, staged.meta.isOtp) {
                    validate(ticket, epoch, seq)
                }
                if (!acknowledge(ticket, epoch, seq)) return
                clipboardSink.feedbackConfirm()
                clipboardSink.notify(if (entryId != null) "Copied again" else buildPasteNextMessage(result) ?: "Clip staged")
            } else {
                clipboardSink.feedbackReject()
                clipboardSink.notify(buildEmptyPasteMessage(result))
            }
        } catch (e: CancellationException) {
            throw e
        } catch (e: Throwable) {
            handleCopyError(epoch, seq, e)
        } finally {
            finishMutation(epoch, seq)
        }
    }

    suspend fun copyLastStagedAgain() {
        val last = _uiState.value.session.lastStagedEntry ?: return
        pasteNext(entryId = last.entryId)
    }

    suspend fun toggleClipInStack(clipId: String) {
        val cleanId = clipId.trim()
        if (cleanId.isEmpty() || _uiState.value.session.locked) return
        val epoch = securityEpoch.get()
        val seq = mutationSeq.incrementAndGet()
        _uiState.update { it.copy(busy = true, error = null) }
        try {
            val raw = transport.call(
                StackOps.ENQUEUE,
                CopiedStackCodec.encodeEnqueueArgs(clipId = cleanId, toggle = true),
            )
            val result = CopiedStackCodec.parseEnqueueResponse(raw)
            if (!applyMutationEnvelopeIfCurrent(epoch, seq, result.envelope)) return
            when (result.action) {
                StackEnqueueAction.ENQUEUED -> {
                    clipboardSink.feedbackConfirm()
                }
                StackEnqueueAction.DEQUEUED -> {
                    clipboardSink.feedbackConfirm()
                }
                StackEnqueueAction.ALREADY_QUEUED -> {
                    clipboardSink.notify("Clip is already in Copied Stack")
                }
                StackEnqueueAction.REJECTED_MISSING -> {
                    clipboardSink.feedbackReject()
                    clipboardSink.notify("Clip is no longer in clipboard history")
                }
                StackEnqueueAction.REJECTED_EXPIRED_OTP -> {
                    clipboardSink.feedbackReject()
                    clipboardSink.notify("Expired verification codes can't be queued")
                }
                StackEnqueueAction.REJECTED_WORK_SAFE -> {
                    clipboardSink.feedbackReject()
                    clipboardSink.notify("Unavailable in this Space")
                }
                StackEnqueueAction.UNKNOWN -> Unit
            }
        } catch (e: CancellationException) {
            throw e
        } catch (e: Throwable) {
            handleError(epoch, seq, e)
        } finally {
            finishMutation(epoch, seq)
        }
    }

    suspend fun enqueueClip(clipId: String) {
        val cleanId = clipId.trim()
        if (cleanId.isEmpty() || _uiState.value.session.locked) return
        val epoch = securityEpoch.get()
        val seq = mutationSeq.incrementAndGet()
        _uiState.update { it.copy(busy = true, error = null) }
        try {
            val raw = transport.call(
                StackOps.ENQUEUE,
                CopiedStackCodec.encodeEnqueueArgs(clipId = cleanId, toggle = false),
            )
            val result = CopiedStackCodec.parseEnqueueResponse(raw)
            if (!applyMutationEnvelopeIfCurrent(epoch, seq, result.envelope)) return
            if (result.action == StackEnqueueAction.ENQUEUED) {
                clipboardSink.feedbackConfirm()
            } else if (result.action != StackEnqueueAction.ALREADY_QUEUED) {
                clipboardSink.feedbackReject()
            }
        } catch (e: CancellationException) {
            throw e
        } catch (e: Throwable) {
            handleError(epoch, seq, e)
        } finally {
            finishMutation(epoch, seq)
        }
    }

    suspend fun loadClips(
        clipIds: List<String>,
        mode: StackMode? = null,
        replace: Boolean = true,
    ) {
        val normalized = normalizeClipIds(clipIds)
        if (_uiState.value.session.locked) return
        val epoch = securityEpoch.get()
        val seq = mutationSeq.incrementAndGet()
        _uiState.update { it.copy(busy = true, error = null) }
        try {
            val raw = transport.call(
                StackOps.LOAD,
                CopiedStackCodec.encodeLoadArgs(clipIds = normalized, mode = mode, replace = replace),
            )
            val result = CopiedStackCodec.parseLoadResponse(raw)
            if (!applyMutationEnvelopeIfCurrent(epoch, seq, result.envelope)) return
            clipboardSink.feedbackConfirm()
            notifyLoadSummary(result)
        } catch (e: CancellationException) {
            throw e
        } catch (e: Throwable) {
            handleError(epoch, seq, e)
        } finally {
            finishMutation(epoch, seq)
        }
    }

    suspend fun removeEntry(entry: StackEntryRef) {
        val session = _uiState.value.session
        if (session.locked) return
        val epoch = securityEpoch.get()
        val seq = mutationSeq.incrementAndGet()
        _uiState.update { it.copy(busy = true, error = null) }
        try {
            val args = if (entry.belongsToSession(session.sessionId)) {
                CopiedStackCodec.encodeRemoveArgs(entryId = entry.entryId)
            } else {
                CopiedStackCodec.encodeRemoveArgs(clipId = entry.clipId)
            }
            val raw = transport.call(StackOps.REMOVE, args)
            val result = CopiedStackCodec.parseRemoveResponse(raw)
            if (!applyMutationEnvelopeIfCurrent(epoch, seq, result.envelope)) return
            if (result.removed) clipboardSink.feedbackConfirm()
        } catch (e: CancellationException) {
            throw e
        } catch (e: Throwable) {
            handleError(epoch, seq, e)
        } finally {
            finishMutation(epoch, seq)
        }
    }

    suspend fun reorderEntry(entry: StackEntryRef, direction: StackReorderDirection) {
        val session = _uiState.value.session
        if (session.locked) return
        val epoch = securityEpoch.get()
        val seq = mutationSeq.incrementAndGet()
        _uiState.update { it.copy(busy = true, error = null) }
        try {
            val args = if (entry.belongsToSession(session.sessionId)) {
                CopiedStackCodec.encodeReorderDirectionArgs(direction = direction, entryId = entry.entryId)
            } else {
                CopiedStackCodec.encodeReorderDirectionArgs(direction = direction, clipId = entry.clipId)
            }
            val raw = transport.call(StackOps.REORDER, args)
            val result = CopiedStackCodec.parseReorderResponse(raw)
            if (!applyMutationEnvelopeIfCurrent(epoch, seq, result.envelope)) return
            if (result.moved) clipboardSink.feedbackConfirm()
        } catch (e: CancellationException) {
            throw e
        } catch (e: Throwable) {
            handleError(epoch, seq, e)
        } finally {
            finishMutation(epoch, seq)
        }
    }

    suspend fun reorderByIndex(fromIndex: Int, toIndex: Int) {
        if (_uiState.value.session.locked) return
        val epoch = securityEpoch.get()
        val seq = mutationSeq.incrementAndGet()
        _uiState.update { it.copy(busy = true, error = null) }
        try {
            val raw = transport.call(
                StackOps.REORDER,
                CopiedStackCodec.encodeReorderIndicesArgs(fromIndex = fromIndex, toIndex = toIndex),
            )
            val result = CopiedStackCodec.parseReorderResponse(raw)
            if (!applyMutationEnvelopeIfCurrent(epoch, seq, result.envelope)) return
            if (result.moved) clipboardSink.feedbackConfirm()
        } catch (e: CancellationException) {
            throw e
        } catch (e: Throwable) {
            handleError(epoch, seq, e)
        } finally {
            finishMutation(epoch, seq)
        }
    }

    suspend fun reverseOrder() {
        if (_uiState.value.session.locked) return
        val epoch = securityEpoch.get()
        val seq = mutationSeq.incrementAndGet()
        _uiState.update { it.copy(busy = true, error = null) }
        try {
            val raw = transport.call(StackOps.REVERSE, CopiedStackCodec.encodeReverseArgs())
            val result = CopiedStackCodec.parseReverseResponse(raw)
            if (!applyMutationEnvelopeIfCurrent(epoch, seq, result.envelope)) return
            if (result.reversed) {
                clipboardSink.feedbackConfirm()
                clipboardSink.notify("Queue order reversed")
            }
        } catch (e: CancellationException) {
            throw e
        } catch (e: Throwable) {
            handleError(epoch, seq, e)
        } finally {
            finishMutation(epoch, seq)
        }
    }

    suspend fun setMode(mode: StackMode) {
        if (_uiState.value.session.locked) return
        updateModeOptions(mode = mode)
    }

    suspend fun flipMode() {
        if (_uiState.value.session.locked) return
        updateModeOptions(flipMode = true)
    }

    suspend fun setKeepItems(keepItems: Boolean) {
        if (_uiState.value.session.locked) return
        updateModeOptions(keepItems = keepItems)
    }

    suspend fun setArmed(armed: Boolean) {
        if (_uiState.value.session.locked) return
        updateModeOptions(armed = armed)
    }

    private suspend fun updateModeOptions(
        mode: StackMode? = null,
        flipMode: Boolean? = null,
        keepItems: Boolean? = null,
        armed: Boolean? = null,
    ) {
        val epoch = securityEpoch.get()
        val seq = mutationSeq.incrementAndGet()
        _uiState.update { it.copy(busy = true, error = null) }
        try {
            val raw = transport.call(
                StackOps.SET_MODE,
                CopiedStackCodec.encodeSetModeArgs(
                    mode = mode,
                    flipMode = flipMode,
                    keepItems = keepItems,
                    armed = armed,
                ),
            )
            val envelope = CopiedStackCodec.parseStateResponse(raw)
            if (!applyMutationEnvelopeIfCurrent(epoch, seq, envelope)) return
            clipboardSink.feedbackConfirm()
        } catch (e: CancellationException) {
            throw e
        } catch (e: Throwable) {
            handleError(epoch, seq, e)
        } finally {
            finishMutation(epoch, seq)
        }
    }

    suspend fun joinAndCopy(separator: String = "\n", clear: Boolean? = null) {
        if (_uiState.value.busy) return
        val session = _uiState.value.session
        if (session.locked) {
            clipboardSink.feedbackReject()
            return
        }
        val shouldClear = clear ?: !session.keepItems
        val epoch = securityEpoch.get()
        val seq = mutationSeq.incrementAndGet()
        _uiState.update { it.copy(busy = true, error = null) }
        try {
            val raw = transport.call(
                StackOps.JOIN,
                CopiedStackCodec.encodeJoinArgs(separator = separator, clear = shouldClear),
            )
            val result = CopiedStackCodec.parseJoinResponse(raw)
            if (!applyMutationEnvelopeIfCurrent(epoch, seq, result.envelope)) return
            if (result.joinedCount > 0 && result.joinedText.isNotEmpty() && !result.envelope.state.locked) {
                val ticket = CopiedStackCodec.unwrapPayload(raw).getString("ticket")
                validate(ticket, epoch, seq)
                clipboardSink.copyJoinedText(result.joinedText, result.orderedClipIds)
                if (!acknowledge(ticket, epoch, seq)) return
                clipboardSink.feedbackConfirm()
                val skipped = result.skippedNonText + result.skippedStale +
                    result.skippedExpiredOtps + result.skippedWorkSafe
                val msg = if (skipped > 0) {
                    "Copied ${result.joinedCount} clips joined ($skipped skipped)"
                } else {
                    "Copied ${result.joinedCount} clips joined"
                }
                clipboardSink.notify(msg)
            } else {
                clipboardSink.feedbackReject()
                clipboardSink.notify("No text clips available to join")
            }
        } catch (e: CancellationException) {
            throw e
        } catch (e: Throwable) {
            handleCopyError(epoch, seq, e)
        } finally {
            finishMutation(epoch, seq)
        }
    }

    suspend fun undo() {
        if (_uiState.value.session.locked) return
        val epoch = securityEpoch.get()
        val seq = mutationSeq.incrementAndGet()
        _uiState.update { it.copy(busy = true, error = null) }
        try {
            val raw = transport.call(StackOps.UNDO, CopiedStackCodec.encodeUndoArgs())
            val result = CopiedStackCodec.parseUndoResponse(raw)
            if (!applyMutationEnvelopeIfCurrent(epoch, seq, result.envelope)) return
            if (result.undone) {
                clipboardSink.feedbackConfirm()
                clipboardSink.notify("Undid ${friendlyUndoLabel(result.action)}")
            } else {
                clipboardSink.feedbackReject()
            }
        } catch (e: CancellationException) {
            throw e
        } catch (e: Throwable) {
            handleError(epoch, seq, e)
        } finally {
            finishMutation(epoch, seq)
        }
    }

    suspend fun redo() {
        if (_uiState.value.session.locked) return
        val epoch = securityEpoch.get()
        val seq = mutationSeq.incrementAndGet()
        _uiState.update { it.copy(busy = true, error = null) }
        try {
            val raw = transport.call(StackOps.REDO, CopiedStackCodec.encodeRedoArgs())
            val result = CopiedStackCodec.parseRedoResponse(raw)
            if (!applyMutationEnvelopeIfCurrent(epoch, seq, result.envelope)) return
            if (result.redone) {
                clipboardSink.feedbackConfirm()
                clipboardSink.notify("Redid ${friendlyUndoLabel(result.action)}")
            } else {
                clipboardSink.feedbackReject()
            }
        } catch (e: CancellationException) {
            throw e
        } catch (e: Throwable) {
            handleError(epoch, seq, e)
        } finally {
            finishMutation(epoch, seq)
        }
    }

    suspend fun clear(resetSession: Boolean = false) {
        val epoch = securityEpoch.incrementAndGet()
        val seq = mutationSeq.incrementAndGet()
        // Immediately drop live display metadata before hitting IO.
        _liveMeta.value = emptyMap()
        _uiState.update { it.copy(busy = true, error = null) }
        try {
            val raw = transport.call(StackOps.CLEAR, CopiedStackCodec.encodeClearArgs(resetSession = resetSession))
            val result = CopiedStackCodec.parseClearResponse(raw)
            if (!applyMutationEnvelopeIfCurrent(epoch, seq, result.envelope)) return
            clipboardSink.feedbackConfirm()
            val msg = if (resetSession) {
                "Copied Stack cleared & session rotated"
            } else if (result.clearedCount > 0) {
                "Cleared ${result.clearedCount} queued clip${plural(result.clearedCount)}"
            } else {
                "Copied Stack cleared"
            }
            clipboardSink.notify(msg)
        } catch (e: CancellationException) {
            throw e
        } catch (e: Throwable) {
            handleError(epoch, seq, e)
        } finally {
            finishMutation(epoch, seq)
        }
    }

    suspend fun setLocked(locked: Boolean, clear: Boolean = false, reason: String? = null) {
        val epoch = securityEpoch.incrementAndGet()
        val seq = mutationSeq.incrementAndGet()
        if (locked) {
            // Scrub all in-memory sensitive references BEFORE awaiting IO.
            scrubLockedState(reason)
        }
        _uiState.update { it.copy(busy = true, error = null) }
        try {
            val raw = transport.call(
                StackOps.LOCK,
                CopiedStackCodec.encodeLockArgs(locked = locked, clear = clear, reason = reason),
            )
            val envelope = CopiedStackCodec.parseStateResponse(raw)
            if (!applyMutationEnvelopeIfCurrent(epoch, seq, envelope)) return
            clipboardSink.feedbackConfirm()
        } catch (e: CancellationException) {
            throw e
        } catch (e: Throwable) {
            handleError(epoch, seq, e)
        } finally {
            finishMutation(epoch, seq)
        }
    }

    suspend fun prune() {
        if (_uiState.value.session.locked) return
        val epoch = securityEpoch.get()
        val seq = mutationSeq.incrementAndGet()
        _uiState.update { it.copy(busy = true, error = null) }
        try {
            val raw = transport.call(StackOps.PRUNE, CopiedStackCodec.encodePruneArgs())
            val result = CopiedStackCodec.parsePruneResponse(raw)
            if (!applyMutationEnvelopeIfCurrent(epoch, seq, result.envelope)) return
            val total = result.prunedStale + result.prunedExpiredOtps
            clipboardSink.feedbackConfirm()
            clipboardSink.notify(
                if (total > 0) "Pruned $total unavailable item${plural(total)}"
                else "Queue is already clean"
            )
        } catch (e: CancellationException) {
            throw e
        } catch (e: Throwable) {
            handleError(epoch, seq, e)
        } finally {
            finishMutation(epoch, seq)
        }
    }

    suspend fun peekNext(): StackPeekResult? {
        if (_uiState.value.busy || pendingRead != null || _uiState.value.session.locked) return null
        val read = readSeq.get()
        val epoch = securityEpoch.get()
        val seqSnapshot = mutationSeq.get()
        return try {
            val raw = transport.call(StackOps.PEEK, CopiedStackCodec.encodePeekArgs())
            val result = CopiedStackCodec.parsePeekResponse(raw)
            if (!isCurrentRead(epoch, seqSnapshot, read)) return null
            applyEnvelope(result.envelope)
            result
        } catch (e: CancellationException) {
            throw e
        } catch (e: Throwable) {
            if (isCurrentRead(epoch, seqSnapshot, read)) {
                handleError(epoch, seqSnapshot, e)
            }
            null
        }
    }

    private suspend fun refreshHistoryCache(expectedEpoch: Long, query: String) {
        if (_uiState.value.session.locked || pendingRead != null) {
            _historyClips.value = emptyList()
            return
        }
        val search = searchSeq.incrementAndGet()
        // shortcut: the engine can't filter by type here, so look through its maximum of 500 clips.
        // Pass the type to the engine if people keep longer histories and miss older ones.
        val picker = _uiState.value
        val limit = if (picker.pickerFilter == ClipFilter.ALL && !picker.pickerPinnedOnly) 120 else 500
        val clips = historySource.searchHistory(query, limit)
        val state = _uiState.value
        if (securityEpoch.get() == expectedEpoch && searchSeq.get() == search &&
            state.pickerOpen && state.pickerQuery == query && !state.session.locked
        ) {
            _historyClips.value = clips
            _uiState.update { it.copy(pickerLoading = false) }
        }
    }

    private suspend fun validate(ticket: String, epoch: Long, seq: Long) {
        val raw = transport.call(StackOps.VALIDATE, JSONObject().put("ticket", ticket))
        currentCoroutineContext().ensureActive()
        check(CopiedStackCodec.unwrapPayload(raw).getBoolean("valid"))
        check(epoch == securityEpoch.get() && seq == mutationSeq.get() && !_uiState.value.session.locked)
    }

    // Once the synchronous write has returned, finish the acknowledgement even if
    // the user immediately switches apps. Never repopulate a disposed screen.
    private suspend fun acknowledge(ticket: String, epoch: Long, seq: Long): Boolean {
        val raw = withContext(NonCancellable) {
            transport.call(StackOps.ACK, JSONObject().put("ticket", ticket))
        }
        val payload = CopiedStackCodec.unwrapPayload(raw)
        val warning = if (payload.isNull("warning")) "" else payload.optString("warning")
        // The clip is copied even when the engine can't return the new queue with the answer.
        val current = if (payload.has("state") || !payload.optBoolean("committed")) {
            applyMutationEnvelopeIfCurrent(epoch, seq, CopiedStackCodec.parseStateResponse(raw))
        } else {
            refresh()
            epoch == securityEpoch.get() && seq == mutationSeq.get()
        }
        if (current && warning.isNotBlank()) {
            clipboardSink.feedbackConfirm()
            clipboardSink.notify(warning)
            return false
        }
        return current
    }

    private suspend fun handleCopyError(epoch: Long, seq: Long, error: Throwable) {
        if (CopiedStackCodec.isLockedError(error)) {
            handleError(epoch, seq, error)
            return
        }
        if (epoch != securityEpoch.get() || seq != mutationSeq.get()) return
        clipboardSink.feedbackReject()
        _liveMeta.value = emptyMap()
        val state = if (pendingRead == null) runCatching { transport.call(StackOps.STATE) }.getOrNull() else null
        if (epoch != securityEpoch.get() || seq != mutationSeq.get()) return
        if (state != null) runCatching { applyEnvelope(CopiedStackCodec.parseStateResponse(state)) }
        val message = when {
            error.message?.contains("exceeds 256 KiB") == true -> "Joined text exceeds 256 KiB. Select fewer clips."
            error.message?.contains("could not mark the code") == true -> "Copied, but could not mark the code as used."
            else -> "Couldn’t confirm the copy. Check the stack and try again."
        }
        _uiState.update { it.copy(error = message) }
    }

    private fun applyMutationEnvelopeIfCurrent(
        expectedEpoch: Long,
        expectedSeq: Long,
        envelope: ParsedStackEnvelope,
    ): Boolean {
        if (securityEpoch.get() != expectedEpoch || mutationSeq.get() != expectedSeq) return false
        applyEnvelope(envelope)
        return true
    }

    private fun isCurrentRead(epoch: Long, seq: Long, read: Long): Boolean =
        securityEpoch.get() == epoch && mutationSeq.get() == seq && readSeq.get() == read

    private fun applyEnvelope(envelope: ParsedStackEnvelope) {
        if (envelope.state.locked) {
            _liveMeta.value = emptyMap()
            _historyClips.value = emptyList()
            _uiState.update {
                it.copy(
                    session = envelope.state.redactedLocked(envelope.state.lockReason),
                    pickerOpen = false,
                    pickerLoading = false,
                    pickerQuery = "",
                    error = null,
                )
            }
        } else if (pendingRead == null) {
            _liveMeta.value = envelope.liveMetaByEntryId
            _uiState.update { it.copy(session = envelope.state, error = null) }
        }
    }

    private fun scrubLockedState(reason: String?) {
        _liveMeta.value = emptyMap()
        _historyClips.value = emptyList()
        _uiState.update {
            it.copy(
                loading = false,
                busy = false,
                session = it.session.redactedLocked(reason),
                pickerOpen = false,
                pickerLoading = false,
                pickerQuery = "",
                error = null,
            )
        }
    }

    private suspend fun handleError(expectedEpoch: Long, expectedSeq: Long, error: Throwable) {
        if (securityEpoch.get() != expectedEpoch || mutationSeq.get() != expectedSeq) return
        clipboardSink.feedbackReject()
        if (CopiedStackCodec.isLockedError(error)) {
            val lockEpoch = securityEpoch.incrementAndGet()
            val lockSeq = mutationSeq.incrementAndGet()
            scrubLockedState(CopiedStackCodec.extractLockedReason(error))
            // The lock recovery read also satisfies any queued invalidation.
            val read = readSeq.incrementAndGet()
            pendingRead = null
            runCatching {
                val stateRaw = transport.call(StackOps.STATE, CopiedStackCodec.encodeStateArgs(false))
                if (isCurrentRead(lockEpoch, lockSeq, read)) {
                    applyEnvelope(CopiedStackCodec.parseStateResponse(stateRaw))
                }
            }
        } else {
            _uiState.update { it.copy(error = CopiedStackCodec.friendlyErrorMessage(error)) }
        }
    }

    private fun notifyLoadSummary(res: StackLoadResult) {
        val rejected = res.rejectedMissing + res.rejectedExpiredOtps + res.rejectedWorkSafe
        when {
            res.loaded > 0 && rejected > 0 ->
                clipboardSink.notify("Queued ${res.loaded} clip${plural(res.loaded)} ($rejected skipped)")
            res.loaded > 0 ->
                clipboardSink.notify("Queued ${res.loaded} clip${plural(res.loaded)}")
            rejected > 0 ->
                clipboardSink.notify("Skipped $rejected unavailable clip${plural(rejected)}")
        }
    }

    private fun buildPasteNextMessage(res: StackPasteNextResult): String? {
        val skipped = res.skippedExpiredOtps + res.skippedStale + res.skippedWorkSafe
        return when {
            res.autoDisarmed -> "Staged last clip · stack complete"
            res.wrapped -> "Staged clip · looped to start"
            skipped > 0 -> "Staged next clip ($skipped skipped)"
            else -> null
        }
    }

    private fun buildEmptyPasteMessage(res: StackPasteNextResult): String = when {
        res.skippedWorkSafe > 0 -> "Remaining clips are hidden in this Space"
        res.skippedExpiredOtps > 0 -> "Skipped expired verification code${plural(res.skippedExpiredOtps)}"
        res.skippedStale > 0 -> "Queued clips were removed from history"
        else -> "Copied Stack is empty"
    }

    private fun plural(count: Int): String = if (count == 1) "" else "s"
}

/**
 * Native Android Copied Stack & sequential paste screen (PRO-81).
 *
 * Root navigation provides outer scaffold, title, and back button; this composable renders
 * scrollable content matching UniSync's Encrypted Precision design system.
 */
@Composable
fun CopiedStackScreen(
    actions: ClipActions,
    modifier: Modifier = Modifier,
    initialIds: List<String> = emptyList(),
) {
    val view = LocalView.current
    val controller = remember(actions, view) {
        CopiedStackController(
            transport = BridgeCopiedStackTransport,
            clipboardSink = ClipActionsStackSink(actions, view),
            historySource = BridgeStackHistorySource,
        )
    }
    CopiedStackScreenBody(
        controller = controller,
        actions = actions,
        initialIds = initialIds,
        modifier = modifier,
    )
}

private enum class PendingStackConfirmation {
    CLEAR_STACK,
    LOCK_AND_CLEAR,
}

@OptIn(ExperimentalMaterial3Api::class, ExperimentalLayoutApi::class)
@Composable
internal fun CopiedStackScreenBody(
    controller: CopiedStackController,
    actions: ClipActions,
    initialIds: List<String>,
    modifier: Modifier = Modifier,
) {
    val c = UniSyncTheme.colors
    val scope = rememberCoroutineScope()
    val ui by controller.uiState.collectAsState()
    val liveMeta by controller.liveMeta.collectAsState()
    val historyClips by controller.historyClips.collectAsState()
    val pendingDeletes by PendingDeletes.pending.collectAsState()
    val initialVersion = remember(controller) { UniSyncBridge.stateVersion.value }
    val listState = rememberLazyListState()
    var nowMs by remember { mutableLongStateOf(System.currentTimeMillis()) }
    var overflowExpanded by remember { mutableStateOf(false) }
    val session = ui.session
    var pendingConfirmation by remember(session.sessionId, session.locked, session.entries, session.lastStagedEntry) {
        mutableStateOf<PendingStackConfirmation?>(null)
    }

    val normalizedInitialIds = remember(initialIds) { normalizeClipIds(initialIds) }
    LaunchedEffect(controller, normalizedInitialIds) {
        controller.initialize(normalizedInitialIds)
    }

    var pausedSinceResume by remember(controller) { mutableStateOf(false) }
    LaunchedEffect(controller) {
        UniSyncBridge.stateVersion.collectLatest { version ->
            if (!pausedSinceResume && version != initialVersion) controller.refresh()
        }
    }

    LifecycleEventEffect(Lifecycle.Event.ON_PAUSE) {
        pausedSinceResume = true
        controller.clearSensitiveInMemoryState()
    }
    LifecycleEventEffect(Lifecycle.Event.ON_RESUME) {
        if (pausedSinceResume) {
            pausedSinceResume = false
            scope.launch { controller.refresh(pruneStale = false) }
        }
    }

    DisposableEffect(controller) {
        onDispose { controller.clearSensitiveInMemoryState() }
    }

    LaunchedEffect(session.locked) {
        if (session.locked) overflowExpanded = false
    }

    val hasLiveOtp = liveMeta.values.any { it.isOtp && !it.isExpired } || historyClips.any { it.isOtp }
    LaunchedEffect(hasLiveOtp, ui.session.lastStagedAtMs != null) {
        while (true) {
            delay(if (hasLiveOtp) 1_000L else 30_000L)
            nowMs = System.currentTimeMillis()
        }
    }

    val queuedClipPositions = remember(session.entries) {
        session.entries.associate { it.clipId.lowercase(Locale.ROOT) to it.position }
    }

    Box(modifier = modifier.fillMaxSize()) {
        LazyColumn(
            state = listState,
            modifier = Modifier
                .fillMaxSize()
                .imePadding(),
            contentPadding = PaddingValues(
                start = UniSyncSpacing.screen,
                end = UniSyncSpacing.screen,
                top = 8.dp,
                bottom = 32.dp,
            ),
            verticalArrangement = Arrangement.spacedBy(UniSyncSpacing.cardGap),
        ) {
            if (ui.loading && session.sessionId.isEmpty()) {
                item(key = "stack-loading") {
                    UniSyncCard(modifier = Modifier.fillMaxWidth()) {
                        Row(
                            modifier = Modifier
                                .fillMaxWidth()
                                .padding(vertical = 12.dp),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(12.dp),
                        ) {
                            CircularProgressIndicator(
                                modifier = Modifier.size(20.dp),
                                strokeWidth = 2.dp,
                                color = c.accent.fg,
                            )
                            Text(
                                text = "Loading Copied Stack…",
                                style = MaterialTheme.typography.bodyMedium,
                                color = c.text.secondary,
                            )
                        }
                    }
                }
            }

            if (ui.error != null) {
                item(key = "stack-error") {
                    StackErrorCard(
                        message = ui.error ?: "",
                        busy = ui.busy,
                        onRetry = { scope.launch { controller.refresh(pruneStale = false) } },
                        onDismiss = controller::clearError,
                    )
                }
            }

            if (session.locked) {
                item(key = "stack-locked") {
                    StackLockedCard(
                        reason = session.lockReason,
                        busy = ui.busy,
                        onUnlock = { scope.launch { controller.setLocked(locked = false) } },
                        onClear = { scope.launch { controller.clear(resetSession = true) } },
                    )
                }
            } else {
                // 1. Hero Sequential Paste / Stage Next Card
                item(key = "stack-hero") {
                    val nextRef = session.nextEntry
                    val nextMeta = nextRef?.let { liveMeta[it.entryId] }
                    val lastRef = session.lastStagedEntry
                    val lastMeta = lastRef?.let { liveMeta[it.entryId] }
                    val hasExpiredOrStale = session.staleCount > 0 ||
                        liveMeta.values.any { it.isOtp && it.isExpired }

                    UniSyncCard(
                        modifier = Modifier.fillMaxWidth(),
                        containerColor = c.surface.raised,
                        borderColor = if (session.armed && session.count > 0) c.accent.border else c.border.subtle,
                    ) {
                        Row(
                            modifier = Modifier.fillMaxWidth(),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(8.dp),
                        ) {
                            FlowRow(
                                modifier = Modifier.weight(1f),
                                horizontalArrangement = Arrangement.spacedBy(6.dp),
                                verticalArrangement = Arrangement.spacedBy(6.dp),
                            ) {
                                UniSyncPill(
                                    text = if (session.armed && session.count > 0) "Ready" else if (session.armed) "Armed" else "Idle",
                                    style = if (session.armed && session.count > 0) PillStyle.ACCENT else PillStyle.NEUTRAL,
                                    icon = Icons.Rounded.Layers,
                                )
                                UniSyncPill(
                                    text = session.mode.shortLabel,
                                    style = PillStyle.INFO,
                                )
                                if (session.keepItems) {
                                    UniSyncPill(
                                        text = "Loop",
                                        style = PillStyle.SUCCESS,
                                        icon = Icons.Rounded.Repeat,
                                    )
                                }
                                if (session.workSafe) {
                                    UniSyncPill(
                                        text = "Work Safe",
                                        style = PillStyle.WARNING,
                                        icon = UniSyncIcons.LocalOnly,
                                    )
                                }
                                UniSyncPill(
                                    text = if (session.stagedCount > 0) {
                                        "${session.stagedCount} staged · ${session.count} left"
                                    } else {
                                        "${session.count} queued"
                                    },
                                    style = PillStyle.NEUTRAL,
                                    uppercase = false,
                                )
                            }

                            StackActionIconButton(
                                icon = UniSyncIcons.LocalOnly,
                                contentDescription = "Lock Copied Stack",
                                enabled = !ui.busy,
                                onClick = {
                                    scope.launch {
                                        controller.setLocked(
                                            locked = true,
                                            clear = false,
                                            reason = "Locked by user",
                                        )
                                    }
                                },
                                tint = c.text.secondary,
                            )

                            Box {
                                StackActionIconButton(
                                    icon = UniSyncIcons.More,
                                    contentDescription = "More stack actions",
                                    enabled = !ui.busy,
                                    onClick = { overflowExpanded = true },
                                    tint = c.text.secondary,
                                )
                                DropdownMenu(
                                    expanded = overflowExpanded,
                                    onDismissRequest = { overflowExpanded = false },
                                    containerColor = c.surface.floating,
                                ) {
                                    DropdownMenuItem(
                                        text = { Text("Join text (new line)", color = c.text.primary) },
                                        enabled = session.count > 0,
                                        onClick = {
                                            overflowExpanded = false
                                            scope.launch { controller.joinAndCopy("\n") }
                                        },
                                    )
                                    DropdownMenuItem(
                                        text = { Text("Join text (tab)", color = c.text.primary) },
                                        enabled = session.count > 0,
                                        onClick = {
                                            overflowExpanded = false
                                            scope.launch { controller.joinAndCopy("\t") }
                                        },
                                    )
                                    DropdownMenuItem(
                                        text = { Text("Join text (comma)", color = c.text.primary) },
                                        enabled = session.count > 0,
                                        onClick = {
                                            overflowExpanded = false
                                            scope.launch { controller.joinAndCopy(", ") }
                                        },
                                    )
                                    HorizontalDivider(color = c.border.subtle)
                                    DropdownMenuItem(
                                        text = { Text("Reverse queue order", color = c.text.primary) },
                                        enabled = session.count > 1,
                                        onClick = {
                                            overflowExpanded = false
                                            scope.launch { controller.reverseOrder() }
                                        },
                                    )
                                    if (hasExpiredOrStale) {
                                        DropdownMenuItem(
                                            text = { Text("Prune stale & expired", color = c.text.primary) },
                                            onClick = {
                                                overflowExpanded = false
                                                scope.launch { controller.prune() }
                                            },
                                        )
                                    }
                                    DropdownMenuItem(
                                        text = { Text("Clear stack", color = c.status.danger.fg) },
                                        enabled = !ui.busy && (session.count > 0 || session.lastStagedEntry != null),
                                        onClick = {
                                            overflowExpanded = false
                                            pendingConfirmation = PendingStackConfirmation.CLEAR_STACK
                                        },
                                    )
                                    DropdownMenuItem(
                                        text = { Text("Lock & clear session", color = c.status.danger.fg) },
                                        enabled = !ui.busy,
                                        onClick = {
                                            overflowExpanded = false
                                            pendingConfirmation = PendingStackConfirmation.LOCK_AND_CLEAR
                                        },
                                    )
                                }
                            }
                        }

                        if (nextRef != null) {
                            Spacer(Modifier.height(10.dp))
                            NextUpPreviewWell(
                                ref = nextRef,
                                meta = nextMeta,
                                plainTextOnly = ui.plainTextOnly,
                                nowMs = nowMs,
                            )
                        }

                        Spacer(Modifier.height(12.dp))

                        Button(
                            onClick = { scope.launch { controller.pasteNext() } },
                            enabled = !ui.busy && session.armed && nextRef != null,
                            colors = ButtonDefaults.buttonColors(
                                containerColor = c.accent.solid,
                                contentColor = c.accent.onSolid,
                                disabledContainerColor = c.surface.overlay,
                                disabledContentColor = c.text.disabled,
                            ),
                            shape = RoundedCornerShape(10.dp),
                            modifier = Modifier
                                .fillMaxWidth()
                                .heightIn(min = 48.dp),
                        ) {
                            Icon(
                                imageVector = UniSyncIcons.Clipboard,
                                contentDescription = null,
                                modifier = Modifier.size(18.dp),
                            )
                            Spacer(Modifier.width(8.dp))
                            Text(
                                text = when {
                                    ui.busy -> "Staging…"
                                    session.count == 0 -> "Stage Next to Clipboard"
                                    !session.armed -> "Stack paused"
                                    session.keepItems -> {
                                        val step = (session.cursorIndex + 1).coerceIn(1, session.count)
                                        "Stage Next ($step/${session.count})"
                                    }
                                    else -> "Stage Next to Clipboard"
                                },
                                style = MaterialTheme.typography.labelLarge,
                                maxLines = 1,
                                overflow = TextOverflow.Ellipsis,
                            )
                        }

                        Spacer(Modifier.height(8.dp))

                        Row(
                            modifier = Modifier.fillMaxWidth(),
                            horizontalArrangement = Arrangement.spacedBy(8.dp),
                            verticalAlignment = Alignment.CenterVertically,
                        ) {
                            OutlinedButton(
                                onClick = { scope.launch { controller.openPicker() } },
                                enabled = !ui.busy,
                                border = BorderStroke(1.dp, c.border.default),
                                shape = RoundedCornerShape(10.dp),
                                contentPadding = PaddingValues(horizontal = 12.dp, vertical = 10.dp),
                                modifier = Modifier
                                    .weight(1f)
                                    .heightIn(min = 48.dp),
                            ) {
                                Icon(
                                    imageVector = UniSyncIcons.Add,
                                    contentDescription = null,
                                    tint = c.accent.fg,
                                    modifier = Modifier.size(18.dp),
                                )
                                Spacer(Modifier.width(6.dp))
                                Text(
                                    text = "Add clips",
                                    color = c.text.primary,
                                    maxLines = 1,
                                    overflow = TextOverflow.Ellipsis,
                                )
                            }

                            OutlinedButton(
                                onClick = { scope.launch { controller.undo() } },
                                enabled = !ui.busy && session.canUndo,
                                border = BorderStroke(
                                    1.dp,
                                    if (session.canUndo) c.border.default else c.border.subtle,
                                ),
                                shape = RoundedCornerShape(10.dp),
                                contentPadding = PaddingValues(horizontal = 12.dp, vertical = 10.dp),
                                modifier = Modifier
                                    .weight(1f)
                                    .heightIn(min = 48.dp),
                            ) {
                                Icon(
                                    imageVector = Icons.AutoMirrored.Rounded.Undo,
                                    contentDescription = null,
                                    tint = if (session.canUndo) c.text.primary else c.text.disabled,
                                    modifier = Modifier.size(18.dp),
                                )
                                Spacer(Modifier.width(6.dp))
                                Text(
                                    text = if (session.canUndo && session.undoLabel != null) {
                                        "Undo ${friendlyUndoLabel(session.undoLabel)}"
                                    } else {
                                        "Undo"
                                    },
                                    color = if (session.canUndo) c.text.primary else c.text.disabled,
                                    maxLines = 1,
                                    overflow = TextOverflow.Ellipsis,
                                )
                            }

                            if (session.canRedo) {
                                StackActionIconButton(
                                    icon = Icons.AutoMirrored.Rounded.Redo,
                                    contentDescription = "Redo last stack change",
                                    enabled = !ui.busy,
                                    onClick = { scope.launch { controller.redo() } },
                                    tint = c.accent.fg,
                                )
                            }
                        }

                        if (lastRef != null && lastMeta != null) {
                            Spacer(Modifier.height(10.dp))
                            CurrentlyStagedBanner(
                                ref = lastRef,
                                meta = lastMeta,
                                stagedAtMs = session.lastStagedAtMs,
                                nowMs = nowMs,
                                busy = ui.busy,
                                onCopyAgain = { scope.launch { controller.copyLastStagedAgain() } },
                            )
                        }
                    }
                }

                // 2. Mode & Behavior Controls Card
                item(key = "stack-controls") {
                    UniSyncCard(modifier = Modifier.fillMaxWidth()) {
                        SectionLabel("Order & Mode")
                        Spacer(Modifier.height(6.dp))
                        SegmentedControl(
                            options = StackMode.entries.toList(),
                            selected = session.mode,
                            label = { it.label },
                            onSelect = { selected ->
                                if (selected != session.mode) {
                                    scope.launch { controller.setMode(selected) }
                                }
                            },
                            modifier = Modifier.fillMaxWidth(),
                        )
                        Spacer(Modifier.height(6.dp))
                        SettingsDivider()
                        SwitchRow(
                            title = "Keep & loop items",
                            subtitle = "Keep clips in the stack and cycle back to the start after staging the last item.",
                            checked = session.keepItems,
                            onCheckedChange = { checked ->
                                scope.launch { controller.setKeepItems(checked) }
                            },
                            enabled = !ui.busy
                        )
                        SettingsDivider()
                        SwitchRow(
                            title = "Stage as plain text",
                            subtitle = "Copy unformatted text without rich HTML when staging text clips.",
                            checked = ui.plainTextOnly,
                            onCheckedChange = controller::setPlainTextOnly,
                            enabled = !ui.busy
                        )
                        SettingsDivider()
                        SwitchRow(
                            title = "Armed for sequential paste",
                            subtitle = if (session.armed) {
                                "Active · switch apps and tap Stage Next between pastes."
                            } else {
                                "Paused · arm the stack to prepare sequential staging."
                            },
                            checked = session.armed,
                            onCheckedChange = { checked ->
                                scope.launch { controller.setArmed(checked) }
                            },
                            enabled = !ui.busy
                        )
                    }
                }

                // 3. Stale Warning Banner (when queued clips were deleted from history)
                if (session.staleCount > 0) {
                    item(key = "stack-stale-banner") {
                        val tone = c.e2ee.attention
                        Row(
                            modifier = Modifier
                                .fillMaxWidth()
                                .clip(RoundedCornerShape(12.dp))
                                .background(tone.bg)
                                .border(1.dp, tone.border, RoundedCornerShape(12.dp))
                                .padding(horizontal = 12.dp, vertical = 10.dp),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(10.dp),
                        ) {
                            Icon(
                                imageVector = UniSyncIcons.Warning,
                                contentDescription = null,
                                tint = tone.fg,
                                modifier = Modifier.size(18.dp),
                            )
                            val staleVerb = if (session.staleCount == 1) "clip is" else "clips are"
                            Text(
                                text = "${session.staleCount} queued $staleVerb no longer in clipboard history.",
                                style = MaterialTheme.typography.bodySmall,
                                color = c.text.primary,
                                modifier = Modifier.weight(1f),
                            )
                            TextButton(
                                enabled = !ui.busy,
                                onClick = { scope.launch { controller.prune() } },
                                modifier = Modifier.heightIn(min = 48.dp),
                            ) {
                                Text("Prune", color = tone.fg)
                            }
                        }
                    }
                }

                // 4. Queue Section Header
                item(key = "stack-queue-header") {
                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(4.dp),
                    ) {
                        SectionLabel(
                            text = if (session.count > 0) "Queue (${session.count})" else "Queue",
                            modifier = Modifier.weight(1f),
                        )
                        if (session.count > 1) {
                            TextButton(
                                enabled = !ui.busy,
                                onClick = { scope.launch { controller.reverseOrder() } },
                                modifier = Modifier.heightIn(min = 48.dp),
                            ) {
                                Icon(
                                    imageVector = Icons.Rounded.SwapVert,
                                    contentDescription = null,
                                    modifier = Modifier.size(16.dp),
                                )
                                Spacer(Modifier.width(4.dp))
                                Text("Reverse")
                            }
                        }
                        if (session.count > 0) {
                            TextButton(
                                enabled = !ui.busy,
                                onClick = { pendingConfirmation = PendingStackConfirmation.CLEAR_STACK },
                                modifier = Modifier.heightIn(min = 48.dp),
                            ) {
                                Text("Clear", color = c.status.danger.fg)
                            }
                        }
                    }
                }

                // 5. Empty State OR Active Queue Items
                if (session.entries.isEmpty()) {
                    item(key = "stack-empty") {
                        StackEmptyCard(
                            busy = ui.busy,
                            onPickClips = { scope.launch { controller.openPicker() } },
                        )
                    }
                } else {
                    itemsIndexed(
                        items = session.entries,
                        key = { _, ref -> ref.entryId.ifEmpty { ref.clipId } },
                    ) { index, ref ->
                        StackQueueItemCard(
                            ref = ref,
                            meta = liveMeta[ref.entryId],
                            index = index,
                            totalCount = session.entries.size,
                            nowMs = nowMs,
                            busy = ui.busy,
                            onMoveToNext = {
                                scope.launch {
                                    controller.reorderEntry(ref, StackReorderDirection.NEXT)
                                }
                            },
                            onMoveUp = {
                                scope.launch {
                                    controller.reorderEntry(ref, StackReorderDirection.UP)
                                }
                            },
                            onMoveDown = {
                                scope.launch {
                                    controller.reorderEntry(ref, StackReorderDirection.DOWN)
                                }
                            },
                            onRemove = {
                                scope.launch { controller.removeEntry(ref) }
                            },
                        )
                    }
                }
            }
        }
    }

    if (ui.pickerOpen && !session.locked) {
        val visibleHistory = remember(historyClips, pendingDeletes, ui.pickerFilter, ui.pickerPinnedOnly, nowMs / 1_000L) {
            historyClips
                .filter { it.id !in pendingDeletes && !it.isExpired(nowMs) }
                .filter { ui.pickerFilter.matches(it) && (!ui.pickerPinnedOnly || it.isPinned) }
        }
        ClipPickerBottomSheet(
            clips = visibleHistory,
            queuedPositions = queuedClipPositions,
            queuedCount = session.count,
            query = ui.pickerQuery,
            filter = ui.pickerFilter,
            pinnedOnly = ui.pickerPinnedOnly,
            loading = ui.pickerLoading,
            busy = ui.busy,
            nowMs = nowMs,
            onQueryChange = { q -> scope.launch { controller.updatePickerQuery(q) } },
            onFilterChange = { filter -> scope.launch { controller.updatePickerFilter(filter) } },
            onTogglePinned = { scope.launch { controller.togglePickerPinned() } },
            onToggleClip = { item -> scope.launch { controller.toggleClipInStack(item.id) } },
            onCaptureNow = actions::captureNow,
            onDismiss = controller::closePicker,
        )
    }

    when (pendingConfirmation) {
        PendingStackConfirmation.CLEAR_STACK -> ConfirmDialog(
            title = "Clear the Copied Stack?",
            text = "Every queued clip leaves the stack. The clips stay in your history.",
            confirmLabel = "Clear stack",
            onConfirm = {
                if (!ui.busy && !session.locked && (session.count > 0 || session.lastStagedEntry != null)) {
                    scope.launch { controller.clear(resetSession = false) }
                }
            },
            onDismiss = { pendingConfirmation = null },
        )
        PendingStackConfirmation.LOCK_AND_CLEAR -> ConfirmDialog(
            title = "Lock and clear this session?",
            text = "This locks the Copied Stack and clears the current queue. The clips stay in your history.",
            confirmLabel = "Lock & clear",
            onConfirm = {
                if (!ui.busy && !session.locked) {
                    scope.launch {
                        controller.setLocked(
                            locked = true,
                            clear = true,
                            reason = "Locked and cleared",
                        )
                    }
                }
            },
            onDismiss = { pendingConfirmation = null },
        )
        null -> Unit
    }
}

@Composable
private fun StackErrorCard(
    message: String,
    busy: Boolean,
    onRetry: () -> Unit,
    onDismiss: () -> Unit,
) {
    val c = UniSyncTheme.colors
    UniSyncCard(
        modifier = Modifier.fillMaxWidth(),
        borderColor = c.status.danger.fg.copy(alpha = 0.45f),
    ) {
        Row(
            modifier = Modifier.fillMaxWidth(),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            Icon(
                imageVector = UniSyncIcons.Warning,
                contentDescription = null,
                tint = c.status.danger.fg,
                modifier = Modifier.size(20.dp),
            )
            Text(
                text = message,
                style = MaterialTheme.typography.bodySmall,
                color = c.text.primary,
                modifier = Modifier.weight(1f),
            )
            TextButton(
                enabled = !busy,
                onClick = onRetry,
                modifier = Modifier.heightIn(min = 48.dp),
            ) {
                Text("Retry", color = c.accent.fg)
            }
            UniSyncIconButton(
                icon = UniSyncIcons.Close,
                contentDescription = "Dismiss error",
                onClick = onDismiss,
                iconSize = 18.dp,
            )
        }
    }
}

@Composable
private fun StackLockedCard(
    reason: String?,
    busy: Boolean,
    onUnlock: () -> Unit,
    onClear: () -> Unit,
) {
    val c = UniSyncTheme.colors
    var confirmingClear by remember { mutableStateOf(false) }
    if (confirmingClear) {
        ConfirmDialog(
            title = "Clear the Copied Stack?",
            text = "Every queued clip leaves the stack. The clips stay in your history.",
            confirmLabel = "Clear and reset",
            onConfirm = { if (!busy) onClear() },
            onDismiss = { confirmingClear = false },
        )
    }
    UniSyncCard(
        modifier = Modifier.fillMaxWidth(),
        borderColor = c.e2ee.attention.border,
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .padding(vertical = 12.dp),
            horizontalAlignment = Alignment.CenterHorizontally,
            verticalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            GlyphCircle(
                icon = UniSyncIcons.LocalOnly,
                tint = c.accent.fg,
                size = 48.dp,
            )
            UniSyncPill(
                text = "Locked",
                style = PillStyle.WARNING,
                icon = UniSyncIcons.LocalOnly,
            )
            Text(
                text = "Copied Stack is locked",
                style = MaterialTheme.typography.titleMedium,
                color = c.text.primary,
                textAlign = TextAlign.Center,
            )
            Text(
                text = reason?.takeIf { it.isNotBlank() }
                    ?: "Queued clips are hidden while locked. Unlock to view or stage items.",
                style = MaterialTheme.typography.bodySmall,
                color = c.text.secondary,
                textAlign = TextAlign.Center,
            )
            Spacer(Modifier.height(4.dp))
            Button(
                onClick = onUnlock,
                enabled = !busy,
                colors = ButtonDefaults.buttonColors(
                    containerColor = c.accent.solid,
                    contentColor = c.accent.onSolid,
                ),
                shape = RoundedCornerShape(10.dp),
                modifier = Modifier
                    .fillMaxWidth()
                    .heightIn(min = 48.dp),
            ) {
                Icon(
                    imageVector = Icons.Rounded.LockOpen,
                    contentDescription = null,
                    modifier = Modifier.size(18.dp),
                )
                Spacer(Modifier.width(8.dp))
                Text("Unlock Stack")
            }
            OutlinedButton(
                onClick = { confirmingClear = true },
                enabled = !busy,
                border = BorderStroke(1.dp, c.border.default),
                shape = RoundedCornerShape(10.dp),
                modifier = Modifier
                    .fillMaxWidth()
                    .heightIn(min = 48.dp),
            ) {
                Text("Clear & Reset Session", color = c.status.danger.fg)
            }
        }
    }
}

@Composable
private fun StackEmptyCard(
    busy: Boolean,
    onPickClips: () -> Unit,
) {
    val c = UniSyncTheme.colors
    UniSyncCard(modifier = Modifier.fillMaxWidth()) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .padding(vertical = 16.dp, horizontal = 8.dp),
            horizontalAlignment = Alignment.CenterHorizontally,
            verticalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            GlyphCircle(
                icon = Icons.Rounded.Layers,
                tint = c.accent.fg,
                size = 48.dp,
            )
            Text(
                text = "No clips queued yet",
                style = MaterialTheme.typography.titleMedium,
                color = c.text.primary,
                textAlign = TextAlign.Center,
            )
            Text(
                text = "Choose clips from your history to paste in order.",
                style = MaterialTheme.typography.bodySmall,
                color = c.text.secondary,
                textAlign = TextAlign.Center,
            )
            Spacer(Modifier.height(4.dp))
            Button(
                onClick = onPickClips,
                enabled = !busy,
                colors = ButtonDefaults.buttonColors(
                    containerColor = c.accent.solid,
                    contentColor = c.accent.onSolid,
                ),
                shape = RoundedCornerShape(10.dp),
                modifier = Modifier.heightIn(min = 48.dp),
            ) {
                Icon(
                    imageVector = UniSyncIcons.Add,
                    contentDescription = null,
                    modifier = Modifier.size(18.dp),
                )
                Spacer(Modifier.width(8.dp))
                Text("Pick clips from history")
            }
        }
    }
}

@Composable
private fun NextUpPreviewWell(
    ref: StackEntryRef,
    meta: StackItemMeta?,
    plainTextOnly: Boolean,
    nowMs: Long,
) {
    val c = UniSyncTheme.colors
    val kind = meta?.clipKind() ?: ClipKind.TEXT
    val shape = RoundedCornerShape(10.dp)
    Column(
        modifier = Modifier
            .fillMaxWidth()
            .clip(shape)
            .background(c.surface.sunken)
            .border(1.dp, c.border.subtle, shape)
            .padding(horizontal = 12.dp, vertical = 10.dp),
        verticalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        Row(
            modifier = Modifier.fillMaxWidth(),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(6.dp),
        ) {
            Text(
                text = "NEXT UP",
                style = UniSyncMicroName,
                color = c.accent.fg,
            )
            Icon(
                imageVector = when {
                    ref.workSafeHidden -> UniSyncIcons.LocalOnly
                    ref.stale || !ref.available -> UniSyncIcons.Warning
                    else -> kindIcon(kind)
                },
                contentDescription = null,
                tint = when {
                    ref.workSafeHidden -> c.status.warning.fg
                    ref.stale || !ref.available -> c.status.danger.fg
                    else -> kindTint(kind)
                },
                modifier = Modifier.size(14.dp),
            )
            Text(
                text = buildItemSubline(ref, meta, nowMs),
                style = UniSyncCaption,
                color = c.text.tertiary,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
                modifier = Modifier.weight(1f),
            )
            if (plainTextOnly && kind != ClipKind.IMAGE && kind != ClipKind.FILE) {
                UniSyncPill(text = "Plain", style = PillStyle.NEUTRAL)
            }
        }
        Text(
            text = buildItemTitle(ref, meta, nowMs),
            style = if (meta?.isCodeSnippet == true || meta?.isOtp == true) {
                UniSyncCode.copy(color = c.text.primary)
            } else {
                MaterialTheme.typography.bodyMedium
            },
            color = if (ref.stale || ref.workSafeHidden) c.text.tertiary else c.text.primary,
            maxLines = 2,
            overflow = TextOverflow.Ellipsis,
        )
    }
}

@Composable
private fun CurrentlyStagedBanner(
    ref: StackEntryRef,
    meta: StackItemMeta,
    stagedAtMs: Long?,
    nowMs: Long,
    busy: Boolean,
    onCopyAgain: () -> Unit,
) {
    val c = UniSyncTheme.colors
    val tone = c.e2ee.online
    val shape = RoundedCornerShape(10.dp)
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .clip(shape)
            .background(tone.bg)
            .border(1.dp, tone.border, shape)
            .padding(start = 12.dp, end = 4.dp, top = 8.dp, bottom = 8.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        Icon(
            imageVector = UniSyncIcons.CheckCircle,
            contentDescription = null,
            tint = tone.fg,
            modifier = Modifier.size(18.dp),
        )
        Column(modifier = Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
            Row(
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(6.dp),
            ) {
                Text(
                    text = "STAGED ON CLIPBOARD",
                    style = UniSyncMicroName,
                    color = tone.fg,
                )
                if (stagedAtMs != null && stagedAtMs > 0L) {
                    Text(
                        text = relativeTime(stagedAtMs, nowMs),
                        style = UniSyncCaption,
                        color = c.text.tertiary,
                    )
                }
            }
            Text(
                text = buildItemTitle(ref, meta, nowMs),
                style = MaterialTheme.typography.bodySmall,
                color = c.text.primary,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
            )
        }
        val canRecopy = !busy && ref.available && !ref.stale && !ref.workSafeHidden && !(meta.isOtp && meta.isExpired)
        TextButton(
            enabled = canRecopy,
            onClick = onCopyAgain,
            modifier = Modifier.heightIn(min = 48.dp),
        ) {
            Text("Copy again", color = if (canRecopy) tone.fg else c.text.disabled)
        }
    }
}

@Composable
private fun StackQueueItemCard(
    ref: StackEntryRef,
    meta: StackItemMeta?,
    index: Int,
    totalCount: Int,
    nowMs: Long,
    busy: Boolean,
    onMoveToNext: () -> Unit,
    onMoveUp: () -> Unit,
    onMoveDown: () -> Unit,
    onRemove: () -> Unit,
) {
    val c = UniSyncTheme.colors
    val kind = meta?.clipKind() ?: ClipKind.TEXT
    val canMoveUp = index > 0
    val canMoveDown = index < totalCount - 1

    UniSyncCard(
        modifier = Modifier.fillMaxWidth(),
        containerColor = if (ref.isNext) c.surface.recess else c.surface.raised,
        borderColor = when {
            ref.stale -> c.status.danger.fg.copy(alpha = 0.4f)
            ref.isNext -> c.accent.border
            else -> c.border.subtle
        },
        contentPadding = PaddingValues(start = 12.dp, end = 4.dp, top = 10.dp, bottom = 6.dp),
    ) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .padding(end = 8.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            UniSyncPill(
                text = if (ref.isNext) "Next" else "#${ref.position}",
                style = when {
                    ref.stale -> PillStyle.DANGER
                    ref.isNext -> PillStyle.ACCENT
                    else -> PillStyle.NEUTRAL
                },
            )
            Icon(
                imageVector = when {
                    ref.workSafeHidden -> UniSyncIcons.LocalOnly
                    ref.stale || !ref.available -> UniSyncIcons.Warning
                    else -> kindIcon(kind)
                },
                contentDescription = null,
                tint = when {
                    ref.workSafeHidden -> c.status.warning.fg
                    ref.stale || !ref.available -> c.status.danger.fg
                    else -> kindTint(kind)
                },
                modifier = Modifier.size(18.dp),
            )
            Column(
                modifier = Modifier.weight(1f),
                verticalArrangement = Arrangement.spacedBy(2.dp),
            ) {
                Text(
                    text = buildItemTitle(ref, meta, nowMs),
                    style = if (meta?.isCodeSnippet == true || meta?.isOtp == true) {
                        UniSyncCode.copy(color = c.text.primary)
                    } else {
                        MaterialTheme.typography.bodyMedium
                    },
                    color = if (ref.stale || ref.workSafeHidden) c.text.tertiary else c.text.primary,
                    maxLines = 2,
                    overflow = TextOverflow.Ellipsis,
                )
                Text(
                    text = buildItemSubline(ref, meta, nowMs),
                    style = UniSyncCaption,
                    color = when {
                        ref.stale -> c.status.danger.fg
                        meta?.isOtp == true && meta.isExpired -> c.status.warning.fg
                        else -> c.text.tertiary
                    },
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
            }
        }

        Row(
            modifier = Modifier.fillMaxWidth(),
            horizontalArrangement = Arrangement.End,
            verticalAlignment = Alignment.CenterVertically,
        ) {
            if (!ref.isNext) {
                StackActionIconButton(
                    icon = Icons.Rounded.VerticalAlignTop,
                    contentDescription = "Make clip #${ref.position} next",
                    enabled = !busy,
                    onClick = onMoveToNext,
                    tint = c.accent.fg,
                    iconSize = 20.dp,
                )
            }
            StackActionIconButton(
                icon = Icons.Rounded.KeyboardArrowUp,
                contentDescription = "Move clip #${ref.position} up",
                enabled = !busy && canMoveUp,
                onClick = onMoveUp,
                tint = c.text.secondary,
                iconSize = 22.dp,
            )
            StackActionIconButton(
                icon = Icons.Rounded.KeyboardArrowDown,
                contentDescription = "Move clip #${ref.position} down",
                enabled = !busy && canMoveDown,
                onClick = onMoveDown,
                tint = c.text.secondary,
                iconSize = 22.dp,
            )
            StackActionIconButton(
                icon = UniSyncIcons.Delete,
                contentDescription = "Remove clip #${ref.position} from stack",
                enabled = !busy,
                onClick = onRemove,
                tint = c.status.danger.fg,
                iconSize = 20.dp,
            )
        }
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun ClipPickerBottomSheet(
    clips: List<PasteItem>,
    queuedPositions: Map<String, Int>,
    queuedCount: Int,
    query: String,
    filter: ClipFilter,
    pinnedOnly: Boolean,
    loading: Boolean,
    busy: Boolean,
    nowMs: Long,
    onQueryChange: (String) -> Unit,
    onFilterChange: (ClipFilter) -> Unit,
    onTogglePinned: () -> Unit,
    onToggleClip: (PasteItem) -> Unit,
    onCaptureNow: () -> Unit,
    onDismiss: () -> Unit,
) {
    val c = UniSyncTheme.colors
    val sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true)

    ModalBottomSheet(
        onDismissRequest = onDismiss,
        sheetState = sheetState,
        shape = RoundedCornerShape(topStart = 28.dp, topEnd = 28.dp),
        containerColor = c.surface.base,
        contentColor = c.text.primary,
        scrimColor = c.scrim,
        dragHandle = { BottomSheetDefaults.DragHandle(color = c.border.control) },
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .navigationBarsPadding()
                .imePadding(),
            verticalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(horizontal = UniSyncSpacing.screen),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                Text(
                    text = "Add clips to stack",
                    style = MaterialTheme.typography.titleMedium,
                    color = c.text.primary,
                    modifier = Modifier.weight(1f),
                )
                UniSyncPill(
                    text = "$queuedCount queued",
                    style = if (queuedCount > 0) PillStyle.ACCENT else PillStyle.NEUTRAL,
                    uppercase = false,
                )
                TextButton(
                    onClick = onDismiss,
                    modifier = Modifier.heightIn(min = 48.dp),
                ) {
                    Text("Done", color = c.accent.fg)
                }
            }

            UniSyncSearchField(
                value = query,
                onValueChange = onQueryChange,
                placeholder = "Search clipboard history…",
                modifier = Modifier.padding(horizontal = UniSyncSpacing.screen),
            )

            UniSyncFilterChips(
                options = ClipFilter.contentFilters,
                overflow = true,
                pinned = pinnedOnly,
                onTogglePinned = onTogglePinned,
                selected = filter,
                label = { it.label },
                onSelect = onFilterChange,
            )

            if (loading && clips.isEmpty()) {
                Box(
                    modifier = Modifier
                        .fillMaxWidth()
                        .heightIn(min = 160.dp),
                    contentAlignment = Alignment.Center,
                ) {
                    CircularProgressIndicator(
                        modifier = Modifier.size(24.dp),
                        strokeWidth = 2.dp,
                        color = c.accent.fg,
                    )
                }
            } else if (clips.isEmpty()) {
                Column(
                    modifier = Modifier
                        .fillMaxWidth()
                        .padding(horizontal = 24.dp, vertical = 28.dp),
                    horizontalAlignment = Alignment.CenterHorizontally,
                    verticalArrangement = Arrangement.spacedBy(10.dp),
                ) {
                    Text(
                        text = if (query.isNotBlank() || filter != ClipFilter.ALL || pinnedOnly) {
                            "No matching clips in clipboard history"
                        } else {
                            "No clips in clipboard history yet"
                        },
                        style = MaterialTheme.typography.bodyMedium,
                        color = c.text.secondary,
                        textAlign = TextAlign.Center,
                    )
                    OutlinedButton(
                        onClick = onCaptureNow,
                        border = BorderStroke(1.dp, c.border.default),
                        modifier = Modifier.heightIn(min = 48.dp),
                    ) {
                        Icon(
                            imageVector = UniSyncIcons.Capture,
                            contentDescription = null,
                            tint = c.accent.fg,
                            modifier = Modifier.size(16.dp),
                        )
                        Spacer(Modifier.width(6.dp))
                        Text("Capture current clipboard", color = c.text.primary)
                    }
                }
            } else {
                LazyColumn(
                    modifier = Modifier
                        .fillMaxWidth()
                        .heightIn(max = 420.dp),
                    contentPadding = PaddingValues(
                        start = UniSyncSpacing.screen,
                        end = UniSyncSpacing.screen,
                        top = 2.dp,
                        bottom = 20.dp,
                    ),
                    verticalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    items(clips, key = { it.id }) { item ->
                        val position = queuedPositions[item.id.lowercase(Locale.ROOT)]
                        val inStack = position != null
                        val kind = item.kind()
                        val shape = RoundedCornerShape(12.dp)
                        Row(
                            modifier = Modifier
                                .fillMaxWidth()
                                .clip(shape)
                                .background(if (inStack) c.surface.recess else c.surface.raised)
                                .border(
                                    1.dp,
                                    if (inStack) c.accent.border else c.border.subtle,
                                    shape,
                                )
                                .clickable(enabled = !busy, role = Role.Button) {
                                    onToggleClip(item)
                                }
                                .padding(horizontal = 12.dp, vertical = 10.dp)
                                .semantics {
                                    val summary = item.spokenSummary()
                                    contentDescription = if (inStack) {
                                        "$summary. Queued at position $position. Tap to remove from Copied Stack."
                                    } else {
                                        "$summary. Tap to add clip to Copied Stack."
                                    }
                                },
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(10.dp),
                        ) {
                            Icon(
                                imageVector = kindIcon(kind),
                                contentDescription = null,
                                tint = kindTint(kind),
                                modifier = Modifier.size(18.dp),
                            )
                            Column(
                                modifier = Modifier.weight(1f),
                                verticalArrangement = Arrangement.spacedBy(2.dp),
                            ) {
                                Text(
                                    text = buildHistoryPickerTitle(item),
                                    style = if (item.isCodeSnippet || item.isOtp) {
                                        UniSyncCode.copy(color = c.text.primary)
                                    } else {
                                        MaterialTheme.typography.bodyMedium
                                    },
                                    color = c.text.primary,
                                    maxLines = 2,
                                    overflow = TextOverflow.Ellipsis,
                                )
                                val subParts = listOfNotNull(
                                    kind.label,
                                    item.originDeviceName.takeIf { it.isNotBlank() },
                                    if (item.isAttachment) formatBytes(item.totalSizeBytes) else null,
                                    relativeTime(item.copiedMs, nowMs),
                                )
                                Text(
                                    text = subParts.joinToString(" · "),
                                    style = UniSyncCaption,
                                    color = c.text.tertiary,
                                    maxLines = 1,
                                    overflow = TextOverflow.Ellipsis,
                                )
                            }
                            if (inStack) {
                                UniSyncPill(
                                    text = if (position == 1) "Next" else "#$position",
                                    style = PillStyle.ACCENT,
                                    icon = UniSyncIcons.Check,
                                )
                            } else {
                                UniSyncPill(
                                    text = "Add",
                                    style = PillStyle.NEUTRAL,
                                    icon = UniSyncIcons.Add,
                                )
                            }
                        }
                    }
                }
            }
        }
    }
}

@Composable
private fun StackActionIconButton(
    icon: ImageVector,
    contentDescription: String,
    enabled: Boolean,
    onClick: () -> Unit,
    modifier: Modifier = Modifier,
    tint: Color = UniSyncTheme.colors.text.secondary,
    iconSize: Dp = 22.dp,
) {
    val c = UniSyncTheme.colors
    Box(
        modifier = modifier
            .minimumInteractiveComponentSize()
            .size(UniSyncSpacing.hitTarget)
            .clip(CircleShape)
            .clickable(enabled = enabled, role = Role.Button, onClick = onClick),
        contentAlignment = Alignment.Center,
    ) {
        Icon(
            imageVector = icon,
            contentDescription = contentDescription,
            tint = if (enabled) tint else c.text.disabled,
            modifier = Modifier.size(iconSize),
        )
    }
}

internal fun stackOtpTitle(code: String?, masked: Boolean, expired: Boolean): String = when {
    expired -> "Expired verification code"
    masked -> "Verification code ••••••"
    code.isNullOrBlank() -> "Verification code"
    else -> formatOtpCode(code.trim())
}

@Composable
private fun buildItemTitle(ref: StackEntryRef, meta: StackItemMeta?, nowMs: Long): String {
    if (ref.workSafeHidden) return "Hidden in this Space"
    if (ref.stale || !ref.available) return "Clip removed from clipboard history"
    if (meta == null) return "Queued clip"
    if (meta.isOtp) {
        return stackOtpTitle(
            meta.previewText,
            masked = UniSyncPrefs.otpMaskByDefault(LocalView.current.context),
            expired = meta.isExpired || meta.expiresAtMs?.let { it <= nowMs } == true,
        )
    }
    return when (meta.clipKind()) {
        ClipKind.IMAGE -> meta.fileName?.takeIf { it.isNotBlank() } ?: "Image"
        ClipKind.FILE -> middleTruncate(meta.fileName?.takeIf { it.isNotBlank() } ?: meta.previewText.ifBlank { "File" }, 42)
        ClipKind.URL -> {
            val raw = meta.previewText.trim()
            if (raw.isNotEmpty()) urlDomain(raw) else "Link"
        }
        ClipKind.CODE -> {
            meta.previewText.lineSequence().firstOrNull()?.trim()?.takeIf { it.isNotEmpty() }
                ?: meta.codeLanguage?.let { "$it snippet" }
                ?: "Code snippet"
        }
        else -> {
            meta.previewText.replace(Regex("\\r?\\n"), " ↵ ").trim()
                .ifBlank { meta.fileName ?: "(empty clip)" }
        }
    }
}

private fun buildItemSubline(ref: StackEntryRef, meta: StackItemMeta?, nowMs: Long): String {
    if (ref.workSafeHidden) return "Switch Spaces to access this clip"
    if (ref.stale || !ref.available) return "Unavailable · Tap Prune to clean up"
    if (meta == null) return "Queued clip"
    val parts = buildList {
        when {
            meta.isOtp -> {
                add("2FA")
                add(if (meta.isExpired) "Expired" else formatOtpCountdown(meta.expiresAtMs, nowMs))
            }
            meta.isCodeSnippet && !meta.codeLanguage.isNullOrBlank() -> add(meta.codeLanguage)
            else -> add(meta.clipKind().label)
        }
        if (meta.originDeviceName.isNotBlank()) add(meta.originDeviceName)
        if ((meta.clipKind() == ClipKind.FILE || meta.clipKind() == ClipKind.IMAGE) && meta.totalSizeBytes > 0L) {
            add(formatBytes(meta.totalSizeBytes))
        }
        if (meta.isPinned) add("Pinned")
    }
    return parts.joinToString(" · ")
}

@Composable
private fun buildHistoryPickerTitle(item: PasteItem): String {
    if (item.isOtp) {
        val otp = item.otpInfo
        val formatted = stackOtpTitle(
            otp?.code,
            masked = UniSyncPrefs.otpMaskByDefault(LocalView.current.context),
            expired = item.isExpired(),
        )
        val svc = otp?.serviceName?.takeIf { it.isNotBlank() }
        return if (svc != null) "$formatted · $svc" else formatted
    }
    return when (item.kind()) {
        ClipKind.IMAGE -> item.fileName?.takeIf { it.isNotBlank() } ?: "Image"
        ClipKind.FILE -> middleTruncate(item.fileName?.takeIf { it.isNotBlank() } ?: item.displayText(), 42)
        ClipKind.URL -> item.urlTitle?.takeIf { it.isNotBlank() } ?: urlDomain(item.displayText())
        else -> item.displayText().replace(Regex("\\r?\\n"), " ↵ ").trim()
    }
}
