package org.unisync.android.ui.state

import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Deferred
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.async
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableSharedFlow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.SharedFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import org.json.JSONObject
import org.unisync.android.nativebridge.UniSyncBridge

/**
 * Durable delete with a 60 s native undo window backed by `UniSyncBridge.restoreItem` (DESIGN.md §8.4).
 *
 * A removed clip is deleted in the engine immediately so the deletion survives process restarts,
 * while its ID remains tracked for 60 s so Undo restores it across the Circle via `nativeRestoreItem`.
 */
object PendingDeletes {
    const val UNDO_WINDOW_MS = 60_000L

    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
    private val restorations = mutableMapOf<String, Job>()
    class Removal(val deadlineMs: Long, val space: String?, internal val removed: Deferred<Boolean>)

    private val _pending = MutableStateFlow<Map<String, Removal>>(emptyMap())
    val pending: StateFlow<Map<String, Removal>> = _pending

    /** Replaced in tests, where there is no engine. */
    internal var engineDelete: (String, Boolean, Boolean) -> Boolean = { itemId, localOnly, confirmed ->
        if (confirmed) {
            UniSyncBridge.deleteItem(itemId, localOnly).optJSONObject("data")?.optBoolean("deleted") == true
        } else {
            val args = JSONObject().put("action", "delete_unconfirmed")
                .put("item_id", itemId).put("local_only", localOnly)
            UniSyncBridge.workspace("shelf.clip.action", args).optInt("affected_count") == 1
        }
    }

    internal var engineRestore: (String) -> Boolean = { itemId ->
        UniSyncBridge.restoreItem(itemId).optJSONObject("data")?.optBoolean("restored") == true ||
            UniSyncBridge.visibleInWorkspace(itemId)
    }

    private val _failures = MutableSharedFlow<String>(extraBufferCapacity = 4)

    /** Messages for removals and restores the engine refused. */
    val failures: SharedFlow<String> = _failures

    @Synchronized
    fun schedule(itemId: String, localOnly: Boolean, confirmed: Boolean = true, space: String? = null) {
        if (itemId in _pending.value) return
        val deadline = System.currentTimeMillis() + UNDO_WINDOW_MS
        val remove = engineDelete
        val previous = restorations[itemId]
        val removed = scope.async {
            previous?.join()
            runCatching { remove(itemId, localOnly, confirmed) }.getOrDefault(false)
        }
        val offer = Removal(deadline, space, removed)
        _pending.update { it + (itemId to offer) }
        scope.launch {
            if (removed.await()) {
                delay(deadline - System.currentTimeMillis())
            } else {
                _failures.tryEmit(if (confirmed) "Couldn't remove this clip" else "Clip changed. Review it before deleting.")
            }
            _pending.update { if (it[itemId] === offer) it - itemId else it }
        }
    }

    @Synchronized
    fun undo(itemId: String) {
        val offer = _pending.value[itemId] ?: return
        _pending.update { it - itemId }
        if (System.currentTimeMillis() >= offer.deadlineMs) return
        val restore = engineRestore
        val job = scope.launch {
            // The native delete may still be running when Undo is tapped.
            if (!offer.removed.await()) return@launch
            if (!runCatching { restore(itemId) }.getOrDefault(false)) {
                _pending.update {
                    if (itemId in it || System.currentTimeMillis() >= offer.deadlineMs) it
                    else it + (itemId to offer)
                }
                _failures.tryEmit("Couldn't restore this clip. Check your Space and try again.")
            }
        }
        restorations[itemId] = job
        job.invokeOnCompletion {
            synchronized(this@PendingDeletes) { restorations.remove(itemId, job) }
        }
    }

    fun undoAll() {
        val ids = _pending.value.keys.toList()
        ids.forEach { undo(it) }
    }
}
