package org.unisync.android.ui.state

import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.flow.MutableSharedFlow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.SharedFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.launch
import kotlinx.coroutines.withTimeoutOrNull
import org.unisync.android.nativebridge.UniSyncBridge

internal val PendingDeletes = PendingDeleteQueue(
    remove = { id, localOnly ->
        val result = UniSyncBridge.deleteItem(id, localOnly)
        result.optBoolean("ok") && result.optJSONObject("data")?.optBoolean("deleted") == true
    },
    restore = { id ->
        val result = UniSyncBridge.restoreItem(id)
        result.optBoolean("ok") && result.optJSONObject("data")?.optBoolean("restored") == true
    }
)

/** Each clip has its own ordered sequence of native mutations, independent of screen rotation. */
internal class PendingDeleteQueue(
    private val remove: (String, Boolean) -> Boolean,
    private val restore: (String) -> Boolean,
    private val windowMs: Long = 60_000L,
    private val nowMs: () -> Long = System::currentTimeMillis
) {
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
    private class Removal(val decision: CompletableDeferred<Boolean>, val job: Job)
    private val latest = mutableMapOf<String, Removal>()

    private val _pending = MutableStateFlow<Map<String, Long>>(emptyMap())

    /** itemId -> epoch-ms deadline until which Undo remains offered. */
    val pending: StateFlow<Map<String, Long>> = _pending

    private val _failures = MutableSharedFlow<String>(extraBufferCapacity = 4)

    /** Messages for removals and restores the engine refused. */
    val failures: SharedFlow<String> = _failures

    /** The snackbar can undo only the removal it was shown for, even if the clip is deleted again. */
    @Synchronized
    fun schedule(itemId: String, localOnly: Boolean): () -> Unit {
        val previous = latest[itemId]
        if (previous != null && !previous.decision.isCompleted) return { undo(itemId, previous) }

        val deadline = nowMs() + windowMs
        val decision = CompletableDeferred<Boolean>()
        val job = scope.launch(start = CoroutineStart.LAZY) {
            previous?.job?.join()
            if (decision.isCompleted) return@launch // Undo won before the delete began.
            if (!runCatching { remove(itemId, localOnly) }.getOrDefault(false)) {
                _failures.tryEmit("Couldn't remove this clip")
                return@launch
            }
            // A blocking JNI call cannot be cancelled. If Undo arrived during that call,
            // restore only after the engine has confirmed the delete.
            withTimeoutOrNull(deadline - nowMs()) { decision.await() }
            decision.complete(false)
            if (decision.await() && !runCatching { restore(itemId) }.getOrDefault(false)) {
                _failures.tryEmit("Couldn't restore this clip")
            }
        }
        val removal = Removal(decision, job)
        latest[itemId] = removal
        _pending.value = _pending.value + (itemId to deadline)
        job.invokeOnCompletion { finish(itemId, removal) }
        job.start()
        return { undo(itemId, removal) }
    }

    @Synchronized
    private fun undo(itemId: String, removal: Removal) {
        if (latest[itemId] !== removal) return
        val deadline = _pending.value[itemId] ?: return
        // Leave an expired removal queued even if a previous restore is still running.
        if (nowMs() >= deadline) return
        removal.decision.complete(true)
        _pending.value = _pending.value - itemId
    }

    @Synchronized
    fun undoAll() {
        _pending.value.keys.forEach { id -> latest[id]?.let { undo(id, it) } }
    }

    @Synchronized
    private fun finish(itemId: String, removal: Removal) {
        if (latest.remove(itemId, removal)) _pending.value = _pending.value - itemId
    }
}
