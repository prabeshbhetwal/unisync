package org.unisync.android.ui.state

import android.content.Context
import android.net.Uri
import org.unisync.android.clipboard.SendStageManager
import org.unisync.android.clipboard.ShareBatch
import org.unisync.android.clipboard.StagedSendResult
import org.unisync.android.clipboard.fileProviderAuthority
import org.unisync.android.clipboard.notEnoughSpace

/**
 * Content shared from another app that UniSync has not stored or sent yet.
 *
 * @property caption text that came along with the attachments
 * @property save adds the content to UniSync. Returns null when it was added but can't be sent on,
 * and throws with a message for the user when it could not be added.
 */
internal class PendingShare(
    val attachments: List<Uri>,
    val caption: String,
    val save: suspend () -> ShareBatch?
)

/** Offers files from another app to [targets] without adding them to the clipboard history. */
internal fun PendingShare.stageAttachments(context: Context): StagedSendResult {
    notEnoughSpace(context, attachments)?.let(::error)
    require(
        attachments.all { uri ->
            val authority = uri.authority?.substringAfterLast('@')
            uri.scheme == "content" && !authority.isNullOrBlank() && authority != fileProviderAuthority(context)
        }
    ) { "Couldn't read the attachment" }
    return SendStageManager.stageUris(context, attachments)
}
