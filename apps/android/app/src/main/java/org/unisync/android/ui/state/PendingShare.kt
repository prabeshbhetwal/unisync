package org.unisync.android.ui.state

import android.content.Context
import android.net.Uri
import org.unisync.android.clipboard.SendStageManager
import org.unisync.android.clipboard.ShareBatch
import org.unisync.android.clipboard.StagedSendResult
import org.unisync.android.clipboard.fileProviderAuthority
import org.unisync.android.clipboard.notEnoughSpace
import org.unisync.android.nativebridge.PeerInfo

/**
 * Content shared from another app that UniSync has not stored or sent yet.
 *
 * @property caption text that came along with the attachments
 * @property texts the shared text itself, when there are no attachments
 * @property save adds the content to UniSync. Returns null when it was added but can't be sent on,
 * and throws with a message for the user when it could not be added.
 */
internal class PendingShare(
    val attachments: List<Uri>,
    val caption: String,
    val texts: List<String> = emptyList(),
    val save: suspend (teamOnly: Boolean) -> ShareBatch?
)

/**
 * A stored text clip syncs with every paired device, so text may only be stored for a send when all
 * of them were chosen. Text for some of them goes as a file, to those devices alone.
 */
internal fun PendingShare.storedForCircle(targets: List<PeerInfo>, peers: List<PeerInfo>): Boolean =
    attachments.isEmpty() && targets.map { it.deviceId }.containsAll(peers.filterNot { it.isSelf }.map { it.deviceId })

/** Prepares the content for a transfer without adding it to the clipboard history. */
internal fun PendingShare.stage(context: Context, checkActive: () -> Unit = {}): StagedSendResult {
    if (attachments.isEmpty()) return SendStageManager.stageTexts(context, texts)
    notEnoughSpace(context, attachments)?.let(::error)
    require(
        attachments.all { uri ->
            val authority = uri.authority?.substringAfterLast('@')
            uri.scheme == "content" && !authority.isNullOrBlank() && authority != fileProviderAuthority(context)
        }
    ) { "Couldn't read the attachment" }
    return SendStageManager.stageUris(context, attachments, checkActive)
}
