package org.unisync.android.ui.screens

import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.lifecycle.ViewModel
import androidx.lifecycle.viewModelScope
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import org.unisync.android.clipboard.ShareBatch
import org.unisync.android.clipboard.ShareCaptureDetails
import org.unisync.android.nativebridge.PasteItem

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

    fun open(items: List<PasteItem>) {
        close()
        if (draft != null || items.isEmpty()) return
        val scope = CoroutineScope(viewModelScope.coroutineContext + SupervisorJob(viewModelScope.coroutineContext[Job]))
        draft = ShareDraft(scope, repository, caption = "") { message ->
            finished = message
            close()
        }
        draft?.state?.destination = ShareDestination.CIRCLE
        batch = ShareBatch(items.map { ShareCaptureDetails(it, null) })
    }

    fun close() {
        if (draft?.state?.busy == true) return
        draft?.scope?.cancel()
        draft = null
        batch = null
    }

    fun messageShown() {
        finished = null
    }
}
