package org.unisync.android.clipboard

import android.app.KeyguardManager
import android.content.Context
import android.os.Build
import android.os.SystemClock
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import org.unisync.android.nativebridge.PasteItem
import org.unisync.android.ui.state.isUniSyncKeyboardDefault
import org.unisync.android.ui.theme.UniSyncPrefs

internal fun canAutoCaptureOnFocus(automaticSync: Boolean, autoCaptureOnOpen: Boolean): Boolean =
    automaticSync && autoCaptureOnOpen

// A foreground service keeps sync alive but cannot read the clipboard. On Android 10+
// only the selected default keyboard can observe copies while another app has focus.
internal fun canAutoCaptureInService(context: Context): Boolean =
    UniSyncPrefs.automaticClipboardSync(context) &&
        context.getSystemService(KeyguardManager::class.java)?.isDeviceLocked == false &&
        (Build.VERSION.SDK_INT < Build.VERSION_CODES.Q || isUniSyncKeyboardDefault(context))

internal fun canAutoCaptureFromDefaultIme(automaticSync: Boolean, explicit: Boolean): Boolean =
    explicit || automaticSync

internal data class PendingRemotePaste(
    val item: PasteItem,
    val revision: Long,
    val accessAtArrival: Long?,
    val backgroundPasteDeadlineElapsedMs: Long
) {
    private var alertContext: Context? = null

    // This alert belongs to the pending entry. An ordinary notification when auto-paste is
    // off must outlive the queue entry, so only track alerts that accompany a retry.
    fun announceWhilePending(context: Context) {
        if (alertContext != null) return
        alertContext = context.applicationContext
        IncomingClipNotification.post(context, item)
    }

    fun dismissPendingAlert() {
        alertContext?.let { IncomingClipNotification.cancel(it) }
        alertContext = null
    }
}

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
        val effectiveMs = item.copiedMs
        if (!item.canPasteAsText || effectiveMs <= 0) return null
        val revision = minOf(effectiveMs, nowMs)
        val newest = newestRemote
        if (newest != null) {
            if (revision < newest.revision) return null
            if (revision == newest.revision) {
                val prior = newest.item
                val priorMs = prior.copiedMs
                if (effectiveMs < priorMs) return null
                if (effectiveMs == priorMs && (item.copiedLogical < prior.copiedLogical ||
                    (item.id == prior.id && item.copiedLogical == prior.copiedLogical))
                ) return null
            }
        }
        // Count time already spent in transit, then age through deep sleep without wall-clock adjustments.
        val remainingMs = BACKGROUND_PASTE_MAX_AGE_MS - (nowMs - revision)
        val entry = PendingRemotePaste(item, revision, accessVersion, SystemClock.elapsedRealtime() + remainingMs)
        newestRemote = entry
        mutablePending.value?.dismissPendingAlert()
        mutablePending.value = entry
        return entry
    }

    fun onAutomaticSyncChanged(enabled: Boolean) {
        if (!enabled) mutablePending.value?.let(::clearIfCurrent)
    }

    fun clearIfCurrent(entry: PendingRemotePaste) {
        if (mutablePending.value !== entry) return
        entry.dismissPendingAlert()
        mutablePending.value = null
    }

    suspend fun processPending(
        entry: PendingRemotePaste,
        currentAccessVersion: Long,
        automaticSyncEnabled: () -> Boolean,
        allowsTextPaste: suspend () -> Boolean,
        canInspectClipboard: () -> Boolean,
        // Returns true once the entry is settled, or false to keep it for a later attempt.
        applyWithoutReading: (PendingRemotePaste) -> Boolean = { false },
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
            if (canInspectClipboard()) {
                // A clip that could not be written stays queued for the next attempt.
                val applied = runCatching {
                    apply(entry.item, entry.revision, entry.accessAtArrival == currentAccessVersion)
                }
                if (applied.isFailure) return false
            } else if (!applyWithoutReading(entry)) {
                return false
            }
        }
        clearIfCurrent(entry)
        return allowsText
    }
}
