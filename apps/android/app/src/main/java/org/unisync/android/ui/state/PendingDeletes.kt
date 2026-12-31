package org.unisync.android.ui.state

import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableSharedFlow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.SharedFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import org.json.JSONObject
import org.unisync.android.nativebridge.UniSyncBridge

internal val PendingDeletes = PendingDeleteQueue()

/** Delete immediately. Keep the exact deletion revision for a 60 s Undo in the original Space. */
internal class PendingDeleteQueue(
    val windowMs: Long = 60_000L,
    private val nowMs: () -> Long = System::currentTimeMillis
) {

    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
    private val restorations = mutableMapOf<String, Job>()
    class Removal(val deadlineMs: Long, val space: String?) {
        internal val removed = CompletableDeferred<JSONObject?>()
        @Volatile internal var undone = false
    }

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
        val deadline = nowMs() + windowMs
        val remove = engineDelete
        val previous = restorations[itemId]
        val offer = Removal(deadline, space)
        _pending.update { it + (itemId to offer) }
        scope.launch {
            previous?.join()
            // A queued deletion must have no side effects if Undo won before the write started.
            if (offer.undone) {
                offer.removed.complete(null)
                return@launch
            }
            val revision = runCatching { remove(itemId, localOnly, confirmed, space ?: "both") }.getOrNull()
            offer.removed.complete(revision)
            if (revision != null) {
                delay(deadline - nowMs())
            } else {
                _failures.tryEmit(if (confirmed) "Couldn’t remove this clip. Check its original Space." else "Clip changed. Review it before deleting.")
            }
            _pending.update { if (it[itemId] === offer) it - itemId else it }
        }
        return offer
    }

    @Synchronized
    fun undo(itemId: String, expected: Removal? = null) {
        val offer = _pending.value[itemId] ?: return
        if (expected != null && offer !== expected) return
        _pending.update { it - itemId }
        if (nowMs() >= offer.deadlineMs) return
        offer.undone = true
        val restore = engineRestore
        val job = scope.launch {
            // The native delete may still be running when Undo is tapped.
            val revision = offer.removed.await() ?: return@launch
            val restored = runCatching { restore(itemId, revision) }
            if (itemId in _pending.value) return@launch
            if (restored.isFailure) {
                _pending.update {
                    if (itemId in it || nowMs() >= offer.deadlineMs) it
                    else it + (itemId to offer)
                }
                _failures.tryEmit("Couldn't restore this clip. Check your Space and try again.")
            } else if (!restored.getOrThrow()) {
                _failures.tryEmit("Undo unavailable. This clip changed or expired.")
            }
        }
        restorations[itemId] = job
        job.invokeOnCompletion {
            synchronized(this@PendingDeleteQueue) { restorations.remove(itemId, job) }
        }
    }

    fun undoAll() {
        _pending.value.forEach { (id, offer) -> undo(id, offer) }
    }
}
