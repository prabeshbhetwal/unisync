package org.unisync.android.ui.state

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
    private val lock = Any()
    private val jobs = HashMap<String, Job>()

    private val _pending = MutableStateFlow<Map<String, Long>>(emptyMap())

    /** itemId -> epoch-ms deadline until which Undo remains offered. */
    val pending: StateFlow<Map<String, Long>> = _pending

    /** Replaced in tests, where there is no engine. */
    internal var engineDelete: (String, Boolean) -> Boolean =
        { itemId, localOnly -> UniSyncBridge.deleteItem(itemId, localOnly).optBoolean("ok") }

    private val _failures = MutableSharedFlow<String>(extraBufferCapacity = 4)

    /** Messages for removals and restores the engine refused. */
    val failures: SharedFlow<String> = _failures

    fun schedule(itemId: String, localOnly: Boolean) {
        val deadline = System.currentTimeMillis() + UNDO_WINDOW_MS
        _pending.update { it + (itemId to deadline) }
        val job = scope.launch {
            val removed = runCatching { engineDelete(itemId, localOnly) }.getOrDefault(false)
            if (!removed) {
                // The clip still exists, so show it again instead of hiding it for a minute.
                _failures.tryEmit("Couldn't remove this clip")
            } else {
                delay(UNDO_WINDOW_MS)
            }
            expire(itemId)
        }
        synchronized(lock) { jobs.put(itemId, job)?.cancel() }
    }

    fun undo(itemId: String) {
        synchronized(lock) { jobs.remove(itemId)?.cancel() }
        _pending.update { it - itemId }
        scope.launch {
            val restored = runCatching { UniSyncBridge.restoreItem(itemId).optBoolean("ok") }.getOrDefault(false)
            if (!restored) _failures.tryEmit("Couldn't restore this clip")
        }
    }

    fun undoAll() {
        val ids = _pending.value.keys.toList()
        ids.forEach { undo(it) }
    }

    private fun expire(itemId: String) {
        synchronized(lock) { jobs.remove(itemId) }
        _pending.update { it - itemId }
    }
}
