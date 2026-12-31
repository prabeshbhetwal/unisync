package org.unisync.android.ui.screens

import android.content.Context
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.lifecycle.ViewModel
import androidx.lifecycle.viewModelScope
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.launch
import org.unisync.android.clipboard.ShareBatch
import org.unisync.android.clipboard.ShareCaptureDetails
import org.unisync.android.nativebridge.PasteItem
import org.unisync.android.nativebridge.PeerInfo
import org.unisync.android.ui.state.ClipDropState

/**
 * Clips being shared from inside UniSync. Rotating the phone keeps the sheet open and keeps following
 * a send that may already have gone out.
 */
internal class InAppShare(val repository: ShareSheetRepository = ShareSheetRepository()) : ViewModel() {
    var batch by mutableStateOf<ShareBatch?>(null)
        private set
    var draft: ShareDraft? = null
        private set

    /** What to tell the user about the last finished share, until [messageShown]. */
    var finished by mutableStateOf<String?>(null)
        private set

    val selection = ClipDropState()
    var sendingSelection by mutableStateOf(false)
        private set
    var selectionSucceeded: Boolean? = null
        private set

    private data class CircleRetry(
        val selectionIds: Set<String>,
        val revisions: Map<String, Pair<Long, Long>>,
        val progress: CircleShareProgress,
        val result: StoredShareResult,
        val note: String
    )

    private var openedSelectionIds: Set<String>? = null
    private var circleRetry: CircleRetry? = null

    /** Keep an explicitly confirmed send and its result across configuration changes. */
    fun sendSelection(context: Context, items: List<PasteItem>, peer: PeerInfo) {
        val target = selection.pendingConfirm ?: return
        if (sendingSelection || target.deviceId != peer.deviceId || peer.isSelf) return
        val ids = selection.selectedIds
        if (ids.isEmpty() || items.map { it.id }.toSet() != ids) {
            selection.cancelConfirm()
            selectionSucceeded = false
            finished = "Review the selection. A clip is no longer available."
            return
        }
        circleRetry = null
        val batch = ShareBatch(items.map { ShareCaptureDetails(it, null) })
        val app = context.applicationContext
        sendingSelection = true
        viewModelScope.launch {
            try {
                val result = repository.sendCircle(app, batch, listOf(peer), "")
                val remaining = remainingRetryIds(items, result)
                if (selection.selectedIds == ids && selection.pendingConfirm == target) {
                    if (remaining.isEmpty()) selection.confirmSend() else selection.selectAll(remaining.toList())
                }
                selectionSucceeded = result.fullyConfirmed
                finished = result.message
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) {
                selectionSucceeded = false
                finished = e.message ?: "Couldn’t send to ${peer.deviceName}"
            } finally {
                if (selection.pendingConfirm == target) selection.cancelConfirm()
                sendingSelection = false
            }
        }
    }

    fun open(items: List<PasteItem>, fromSelection: Boolean = false) {
        close()
        if (draft != null || items.isEmpty()) return
        val scope = CoroutineScope(viewModelScope.coroutineContext + SupervisorJob(viewModelScope.coroutineContext[Job]))
        val revisions = clipRevisions(items)
        openedSelectionIds = selection.selectedIds.takeIf { fromSelection && it == revisions.keys }
        // Each actual selection change replaces the set, even if the same IDs are picked later.
        val retry = circleRetry?.takeIf { it.selectionIds === openedSelectionIds && it.revisions == revisions }
        circleRetry = null
        val created = ShareDraft(scope, repository, caption = "") { message ->
            if (selection.selectedIds === openedSelectionIds) {
                selection.clear()
                selectionSucceeded = true
            }
            openedSelectionIds = null
            finished = message
            close()
        }
        created.state.destination = ShareDestination.CIRCLE
        if (retry != null) {
            created.state.circleNote = retry.note
            created.circleSession.restoreRetry(retry.progress, retry.result)
        }
        draft = created
        batch = ShareBatch(items.map { ShareCaptureDetails(it, null) })
    }

    fun close() {
        val current = draft ?: return
        if (current.state.busy) return
        val session = current.circleSession
        val partial = session.lastResult
        if (partial != null && selection.selectedIds === openedSelectionIds) {
            val items = batch?.records?.map { it.item }.orEmpty()
            // Keep ambiguous offers attached to the same dock selection. Reopening
            // can then show Check Transfers without issuing another offer.
            val remainingIds = remainingRetryIds(items, partial) + if (session.progress.unconfirmedFilePeers.isNotEmpty()) {
                items.filter { it.isAttachment }.map { it.id }
            } else emptyList()
            val remaining = items.filter { it.id in remainingIds }
            if (remaining.isEmpty()) {
                selection.clear()
            } else {
                selection.selectAll(remaining.map { it.id })
                circleRetry = CircleRetry(
                    selection.selectedIds, clipRevisions(remaining), session.progress, partial, current.state.circleNote
                )
            }
        }
        current.scope.cancel()
        draft = null
        batch = null
        openedSelectionIds = null
    }

    fun messageShown() {
        finished = null
        selectionSucceeded = null
    }

    private fun clipRevisions(items: List<PasteItem>): Map<String, Pair<Long, Long>> =
        items.associate { it.id to (it.updatedMs to it.updatedLogical) }

    private fun remainingRetryIds(items: List<PasteItem>, result: StoredShareResult): Set<String> = buildSet {
        if (result.failedFilePeers.isNotEmpty()) {
            items.filter { it.isAttachment }.forEach { add(it.id) }
        }
        addAll(result.unacknowledgedText)
    }
}
