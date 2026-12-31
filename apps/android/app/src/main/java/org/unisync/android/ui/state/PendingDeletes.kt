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

/** Delete immediately. Keep the exact deletion revision for a 60 s Undo in the original Space. */
object PendingDeletes {
    const val UNDO_WINDOW_MS = 60_000L

    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
    private val restorations = mutableMapOf<String, Job>()
    class Removal(val deadlineMs: Long, val space: String?, internal val removed: Deferred<JSONObject?>)

    private val _pending = MutableStateFlow<Map<String, Removal>>(emptyMap())
    val pending: StateFlow<Map<String, Removal>> = _pending

    /** Replaced in tests, where there is no engine. */
    internal var engineDelete: (String, Boolean, Boolean, String) -> JSONObject? = { itemId, localOnly, confirmed, space ->
        val args = JSONObject().put("action", if (confirmed) "delete_for_undo" else "delete_unconfirmed")
            .put("expected_scope", space)
            .put("item_id", itemId).put("local_only", localOnly)
        UniSyncBridge.workspace("shelf.clip.action", args).optJSONObject("undo_revisions")?.optJSONObject(itemId)
    }

    internal var engineRestore: (String, JSONObject) -> Boolean = { itemId, revision ->
        val args = JSONObject().put("action", "undo_delete").put("item_id", itemId).put("undo_revision", revision)
        val result = runCatching { UniSyncBridge.workspace("shelf.clip.action", args) }
        val restored = result.getOrNull()?.optInt("affected_count") == 1 || UniSyncBridge.visibleInWorkspace(itemId)
        if (!restored) result.getOrThrow() // A temporary error can be retried, a stale deletion cannot.
        restored
    }

    private val _failures = MutableSharedFlow<String>(extraBufferCapacity = 4)

    /** Messages for removals and restores the engine refused. */
    val failures: SharedFlow<String> = _failures

    @Synchronized
    fun schedule(itemId: String, localOnly: Boolean, confirmed: Boolean = true, space: String? = null): Removal? {
        if (itemId in _pending.value) return null
        val deadline = System.currentTimeMillis() + UNDO_WINDOW_MS
        val remove = engineDelete
        val previous = restorations[itemId]
        val removed = scope.async {
            previous?.join()
            runCatching { remove(itemId, localOnly, confirmed, space ?: "both") }.getOrNull()
        }
        val offer = Removal(deadline, space, removed)
        _pending.update { it + (itemId to offer) }
        scope.launch {
            if (removed.await() != null) {
                delay(deadline - System.currentTimeMillis())
            } else {
                _failures.tryEmit(if (confirmed) "Couldn’t remove this clip. Check its original Space." else "Clip changed. Review it before deleting.")
            }
            _pending.update { if (it[itemId] === offer) it - itemId else it }
        }
        return offer
    }

    @Synchronized
    fun undo(itemId: String) {
        val offer = _pending.value[itemId] ?: return
        _pending.update { it - itemId }
        if (System.currentTimeMillis() >= offer.deadlineMs) return
        val restore = engineRestore
        val job = scope.launch {
            // The native delete may still be running when Undo is tapped.
            val revision = offer.removed.await() ?: return@launch
            val restored = runCatching { restore(itemId, revision) }
            if (itemId in _pending.value) return@launch
            if (restored.isFailure) {
                _pending.update {
                    if (itemId in it || System.currentTimeMillis() >= offer.deadlineMs) it
                    else it + (itemId to offer)
                }
                _failures.tryEmit("Couldn't restore this clip. Check your Space and try again.")
            } else if (!restored.getOrThrow()) {
                _failures.tryEmit("Undo unavailable. This clip changed or expired.")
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
