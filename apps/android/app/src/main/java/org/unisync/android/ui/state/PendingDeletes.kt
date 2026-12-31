package org.unisync.android.ui.state

import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.flow.MutableSharedFlow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.SharedFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import kotlinx.coroutines.withTimeoutOrNull
import org.unisync.android.nativebridge.UniSyncBridge

/**
 * Durable delete with a 60 s native undo window backed by `UniSyncBridge.restoreItem` (DESIGN.md §8.4).
 *
 * A removed clip is deleted in the engine immediately so the deletion survives process restarts,
 * while its ID remains tracked for 60 s so Undo restores it across the Circle via `nativeRestoreItem`.
 */
object PendingDeletes {
    const val UNDO_WINDOW_MS = 60_000L

    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO.limitedParallelism(1))
    private val undoRequests = HashMap<String, CompletableDeferred<Unit>>()

    private val _pending = MutableStateFlow<Map<String, Long>>(emptyMap())

    /** itemId -> epoch-ms deadline until which Undo remains offered. */
    val pending: StateFlow<Map<String, Long>> = _pending

    /** Replaced in tests, where there is no engine. */
    internal var engineDelete: (String, Boolean) -> Boolean =
        { itemId, localOnly -> UniSyncBridge.deleteItem(itemId, localOnly).optBoolean("ok") }

    internal var engineRestore: (String) -> Boolean =
        { itemId -> UniSyncBridge.restoreItem(itemId).optBoolean("ok") }

    private val _failures = MutableSharedFlow<String>(extraBufferCapacity = 4)

    /** Messages for removals and restores the engine refused. */
    val failures: SharedFlow<String> = _failures

    @Synchronized
    fun schedule(itemId: String, localOnly: Boolean) {
        if (itemId in undoRequests) return
        val deadline = System.currentTimeMillis() + UNDO_WINDOW_MS
        val undo = CompletableDeferred<Unit>()
        undoRequests[itemId] = undo
        _pending.update { it + (itemId to deadline) }
        val remove = engineDelete
        val restore = engineRestore
        scope.launch {
            // A quick Undo must wait for a successful native delete, even if the write is slow.
            val removed = runCatching { remove(itemId, localOnly) }.getOrDefault(false)
            if (!removed) {
                _failures.tryEmit("Couldn't remove this clip")
            } else {
                withTimeoutOrNull(deadline - System.currentTimeMillis()) { undo.await() }
                if (undo.isCompleted && !runCatching { restore(itemId) }.getOrDefault(false)) {
                    _failures.tryEmit("Couldn't restore this clip")
                }
            }
            synchronized(this@PendingDeletes) {
                if (undoRequests.remove(itemId, undo)) _pending.update { it - itemId }
            }
        }
    }

    @Synchronized
    fun undo(itemId: String) {
        val deadline = _pending.value[itemId] ?: return
        val undo = undoRequests.remove(itemId) ?: return
        _pending.update { it - itemId }
        if (System.currentTimeMillis() < deadline) undo.complete(Unit)
    }

    fun undoAll() {
        val ids = _pending.value.keys.toList()
        ids.forEach { undo(it) }
    }
}
