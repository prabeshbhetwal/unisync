package org.unisync.android.clipboard

import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import org.unisync.android.nativebridge.PasteItem

internal fun canAutoCaptureOnFocus(automaticSync: Boolean, autoCaptureOnOpen: Boolean): Boolean =
    automaticSync && autoCaptureOnOpen

internal fun canAutoCaptureLegacy(automaticSync: Boolean): Boolean = automaticSync

internal fun canAutoCaptureFromDefaultIme(automaticSync: Boolean, explicit: Boolean): Boolean =
    explicit || automaticSync

internal data class PendingRemotePaste(
    val item: PasteItem,
    val revision: Long,
    val accessAtArrival: Long?
)

/**
 * Tracks the newest remote text item awaiting Android clipboard inspection for automatic Paste.
 *
 * Turning per-device automatic clipboard sync off drops any queued arrival and prevents new
 * arrivals from queueing so they cannot retroactively overwrite the clipboard later.
 */
internal class IncomingPasteQueue {
    private val mutablePending = MutableStateFlow<PendingRemotePaste?>(null)
    val pending: StateFlow<PendingRemotePaste?> = mutablePending.asStateFlow()
    private var newestRemote: PendingRemotePaste? = null

    fun onRemotePaste(
        item: PasteItem,
        nowMs: Long,
        automaticSyncEnabled: Boolean,
        accessVersion: Long?
    ): PendingRemotePaste? {
        if (!automaticSyncEnabled) return null
        val effectiveMs = maxOf(item.updatedMs, item.createdMs)
        if (!item.canPasteAsText || effectiveMs <= 0) return null
        val revision = minOf(effectiveMs, nowMs)
        val newest = newestRemote
        if (newest != null) {
            if (revision < newest.revision) return null
            if (item.id == newest.item.id && revision <= newest.revision) return null
        }
        val entry = PendingRemotePaste(item, revision, accessVersion)
        newestRemote = entry
        mutablePending.value = entry
        return entry
    }

    fun onAutomaticSyncChanged(enabled: Boolean) {
        if (!enabled) mutablePending.value = null
    }

    fun clearIfCurrent(entry: PendingRemotePaste) {
        if (mutablePending.value === entry) mutablePending.value = null
    }

    suspend fun processPending(
        entry: PendingRemotePaste,
        currentAccessVersion: Long,
        automaticSyncEnabled: () -> Boolean,
        allowsTextPaste: suspend () -> Boolean,
        canInspectClipboard: () -> Boolean,
        apply: (PasteItem, Long, Boolean) -> Unit
    ): Boolean {
        if (!automaticSyncEnabled()) {
            clearIfCurrent(entry)
            return false
        }
        val allowsText = allowsTextPaste()
        if (mutablePending.value !== entry) return false
        if (!automaticSyncEnabled()) {
            clearIfCurrent(entry)
            return false
        }
        if (allowsText) {
            if (!canInspectClipboard()) return false
            apply(entry.item, entry.revision, entry.accessAtArrival == currentAccessVersion)
        }
        clearIfCurrent(entry)
        return allowsText
    }
}
