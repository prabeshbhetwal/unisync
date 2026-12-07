package org.unisync.android.ui.state

import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import org.unisync.android.nativebridge.UniSyncBridge

/**
 * Deferred delete with a 60 s undo window (DESIGN.md §8.4).
 *
 * A removed clip disappears from the feed immediately (its id is in [pending]); the real
 * `UniSyncBridge.deleteItem` only runs once the undo window elapses. The process stays alive
 * through `UniSyncForegroundService`, so the timer survives leaving the app.
 */
object PendingDeletes {
    const val UNDO_WINDOW_MS = 60_000L

    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
    private val lock = Any()
    private val jobs = HashMap<String, Job>()

    private val _pending = MutableStateFlow<Map<String, Long>>(emptyMap())

    /** itemId -> epoch-ms deadline at which the delete is committed. */
    val pending: StateFlow<Map<String, Long>> = _pending

    fun schedule(itemId: String, localOnly: Boolean) {
        val deadline = System.currentTimeMillis() + UNDO_WINDOW_MS
        _pending.update { it + (itemId to deadline) }
        val job = scope.launch {
            delay(UNDO_WINDOW_MS)
            commit(itemId, localOnly)
        }
        synchronized(lock) { jobs.put(itemId, job)?.cancel() }
    }

    fun undo(itemId: String) {
        synchronized(lock) { jobs.remove(itemId)?.cancel() }
        _pending.update { it - itemId }
    }

    fun undoAll() {
        val ids = _pending.value.keys.toList()
        ids.forEach { undo(it) }
    }

    private fun commit(itemId: String, localOnly: Boolean) {
        runCatching { UniSyncBridge.deleteItem(itemId, localOnly) }
        synchronized(lock) { jobs.remove(itemId) }
        _pending.update { it - itemId }
    }
}
