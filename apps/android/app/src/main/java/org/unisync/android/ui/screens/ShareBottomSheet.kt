package org.unisync.android.ui.screens

import android.content.Context
import android.net.Uri
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Button
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.FilterChip
import androidx.compose.material3.FilterChipDefaults
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.ModalBottomSheetProperties
import androidx.compose.material3.SheetValue
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.json.JSONObject
import org.unisync.android.clipboard.CaptureResult
import org.unisync.android.clipboard.ClipboardFiles
import org.unisync.android.clipboard.SendStageManager
import org.unisync.android.clipboard.ShareBatch
import org.unisync.android.clipboard.StagedSendResult
import org.unisync.android.clipboard.notEnoughSpace
import org.unisync.android.clipboard.offerToRecipients
import org.unisync.android.service.UniSyncForegroundService
import org.unisync.android.ui.components.announced
import org.unisync.android.ui.components.asHeading
import org.unisync.android.ui.state.PendingShare
import org.unisync.android.ui.state.stage
import org.unisync.android.nativebridge.PasteItem
import org.unisync.android.nativebridge.PeerInfo
import org.unisync.android.nativebridge.UniSyncBridge
import org.unisync.android.ui.components.SettingsDivider
import org.unisync.android.ui.components.UniSyncCard
import org.unisync.android.ui.theme.LocalUniSyncColors

private val DefaultShareTransport = WorkspaceTransport { operation, args ->
    UniSyncBridge.workspace(operation, args)
}

/** Attachment resolution and transfer offers use the native file API, independently of clip sync. */
internal class ShareFileTransport(
    val paired: () -> List<PeerInfo>? = { UniSyncBridge.getStatus()?.peers },
    val originals: suspend (Context, PasteItem) -> List<Uri> = { context, item ->
        ClipboardFiles.get(context, item).map { it.uri(context) }
    },
    val visible: (String) -> Boolean = UniSyncBridge::visibleInWorkspace,
    val send: (String, List<String>, String?, List<String>) -> JSONObject = UniSyncBridge::sendFiles,
    val awaitEngine: suspend () -> Boolean = UniSyncForegroundService::awaitEngine
)

/**
 * Tracks what has already been offered or delivered per peer within one Circle send session,
 * so retries never re-offer files to peers that already received (or may have received) an offer
 * and never re-send text clips that a peer already acknowledged.
 */
internal data class CircleShareProgress(
    val offeredFilePeers: Set<String> = emptySet(),
    val unconfirmedFilePeers: Set<String> = emptySet(),
    val deliveredTextByPeer: Map<String, Set<String>> = emptyMap(),
    val localNoteSaved: Boolean = false
) {
    /** Peers that must not receive another automatic file offer on retry. */
    val skipFileOfferPeers: Set<String> get() = offeredFilePeers + unconfirmedFilePeers

    fun textDelivered(peerId: String, clipId: String): Boolean =
        deliveredTextByPeer[peerId]?.contains(clipId) == true

    fun merge(result: StoredShareResult): CircleShareProgress {
        val mergedText = deliveredTextByPeer.mapValues { it.value.toMutableSet() }.toMutableMap()
        result.deliveredTextByPeer.forEach { (peerId, ids) ->
            mergedText.getOrPut(peerId) { mutableSetOf() }.addAll(ids)
        }
        val offered = offeredFilePeers + result.offeredFilePeers
        return CircleShareProgress(
            offeredFilePeers = offered,
            unconfirmedFilePeers = (unconfirmedFilePeers + result.unconfirmedFilePeers) - offered,
            deliveredTextByPeer = mergedText.mapValues { it.value.toSet() },
            localNoteSaved = localNoteSaved || result.localNoteSaved
        )
    }
}

internal data class StoredShareResult(
    val message: String,
    val unacknowledgedText: Set<String> = emptySet(),
    val offeredFilePeers: Set<String> = emptySet(),
    val failedFilePeers: Set<String> = emptySet(),
    val unconfirmedFilePeers: Set<String> = emptySet(),
    val deliveredTextByPeer: Map<String, Set<String>> = emptyMap(),
    val unacknowledgedTextByPeer: Map<String, Set<String>> = emptyMap(),
    val localNoteSaved: Boolean = false
) {
    val hasRetryableFailures: Boolean
        get() = failedFilePeers.isNotEmpty() || unacknowledgedTextByPeer.any { it.value.isNotEmpty() }

    val fullyConfirmed: Boolean
        get() = !hasRetryableFailures && unconfirmedFilePeers.isEmpty()

    /** Peers that still have definitely-failed file offers or unacknowledged text clips. */
    val retryPeerIds: Set<String>
        get() = failedFilePeers + unacknowledgedTextByPeer.filterValues { it.isNotEmpty() }.keys
}

private data class FileOfferResult(
    val message: String,
    val offeredPeerIds: Set<String>,
    val failedPeerIds: Set<String>,
    val unconfirmedPeerIds: Set<String>
)

private fun formatFileOfferMessage(
    recipients: List<PeerInfo>,
    offeredIds: Set<String>,
    failedIds: Set<String>,
    unconfirmedIds: Set<String>
): String {
    val byId = recipients.associateBy { it.deviceId }
    val parts = mutableListOf<String>()
    if (offeredIds.isNotEmpty()) {
        parts += if (recipients.size == 1 && offeredIds.size == 1) {
            "Transfer offered to ${recipients.single().deviceName}. Check Transfers on that device"
        } else {
            "Started sending to ${offeredIds.size} of ${recipients.size} devices"
        }
    }
    if (failedIds.isNotEmpty()) {
        parts += if (failedIds.size == 1) {
            val name = byId[failedIds.single()]?.deviceName ?: "the selected device"
            if (offeredIds.isEmpty() && unconfirmedIds.isEmpty()) {
                "Couldn’t start the transfer to $name. Check that the receiving device is online and still paired"
            } else {
                "Couldn’t start transfer to $name"
            }
        } else {
            if (offeredIds.isEmpty() && unconfirmedIds.isEmpty()) {
                "Couldn’t start the transfer. Check that the receiving devices are online and still paired"
            } else {
                "Couldn’t start transfer to ${failedIds.size} devices"
            }
        }
    }
    if (unconfirmedIds.isNotEmpty()) {
        parts += if (unconfirmedIds.size == 1) {
            val name = byId[unconfirmedIds.single()]?.deviceName ?: "the selected device"
            "Couldn’t confirm the transfer to $name. Check recent transfers before retrying"
        } else {
            "Couldn’t confirm transfer to ${unconfirmedIds.size} devices. Check recent transfers before retrying"
        }
    }
    return parts.joinToString(". ")
}

private fun formatUnconfirmedOnlyMessage(recipients: List<PeerInfo>, unconfirmedIds: Set<String>): String {
    val relevant = recipients.filter { it.deviceId in unconfirmedIds }
    return if (relevant.size == 1) {
        "Couldn’t confirm the transfer to ${relevant.single().deviceName}. Check recent transfers before retrying"
    } else {
        "Check recent transfers before retrying"
    }
}

/** Retains per-draft Circle delivery progress across configuration changes for both in-app and system shares. */
internal class CircleShareSession(
    private val scope: CoroutineScope,
    private val state: ShareDraftState,
    private val onDone: (String) -> Unit
) {
    var progress by mutableStateOf(CircleShareProgress())
        private set
    var lastResult by mutableStateOf<StoredShareResult?>(null)
        private set

    fun restoreRetry(savedProgress: CircleShareProgress, result: StoredShareResult) {
        progress = savedProgress
        lastResult = result
        state.circleDeviceIds = result.retryPeerIds
        state.error = result.message
    }

    fun send(action: suspend (CircleShareProgress) -> StoredShareResult) {
        if (state.busy) return
        val currentProgress = progress
        state.beginSend()
        scope.launch {
            try {
                val result = action(currentProgress)
                val updated = currentProgress.merge(result)
                progress = updated
                lastResult = result
                val hasUnconfirmed = updated.unconfirmedFilePeers.isNotEmpty() || result.unconfirmedFilePeers.isNotEmpty()
                when {
                    result.hasRetryableFailures -> {
                        state.circleDeviceIds = result.retryPeerIds
                        state.stop(result.message)
                    }
                    hasUnconfirmed -> {
                        // Never pre-select unconfirmed peers for blind re-offer; keep sheet open with honest status.
                        state.circleDeviceIds = emptySet()
                        val message = if (result.unconfirmedFilePeers.isEmpty() && updated.unconfirmedFilePeers.isNotEmpty()) {
                            "${result.message}. Check recent transfers before retrying any unconfirmed device"
                        } else {
                            result.message
                        }
                        state.stop(message)
                    }
                    else -> {
                        state.stop(null)
                        onDone(result.message)
                    }
                }
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) {
                state.stop(e.message ?: "Could not share this clip")
            }
        }
    }
}

/** Thin repository over the share/dispatch FFI surface (REMOTE_AND_SHARE.md). */
internal class ShareSheetRepository(
    private val transport: WorkspaceTransport = DefaultShareTransport,
    private val files: ShareFileTransport = ShareFileTransport()
) {
    private val dispatch = TeamDispatchRepository(transport)

    private suspend fun invoke(operation: String, args: JSONObject = JSONObject()): JSONObject =
        withContext(Dispatchers.IO) { transport.call(operation, args) }

    suspend fun review(itemIds: List<String>): TeamShareReview {
        val clips = loadSharedItems(itemIds)
        val screen = dispatch.screenItems(itemIds, DispatchTargetSpace.WORK)
        return ShareSheetLogic.review(itemIds, clips, screen, dispatch.listTeams())
    }

    /** Who a share can go to, before there is a stored clip to review. */
    suspend fun rosters(): ShareRosters {
        val selfUserId = dispatch.loadClips(limit = 1).localUserId
        check(selfUserId.isNotBlank()) { "Could not verify your team identity." }
        return ShareRosters(dispatch.listTeams(), selfUserId)
    }

    /** Loads the shared items (review versions + local user id for self-exclusion). */
    suspend fun loadSharedItems(itemIds: List<String>): DispatchClipsResult = dispatch.loadClips(ids = itemIds)

    suspend fun existingDescription(itemId: String): String? {
        val data = invoke("share.metadata", JSONObject().put("item_id", itemId))
        return data.optString("description").takeIf { it.isNotBlank() && it != "null" }
    }

    suspend fun setMetadata(itemId: String, ticket: String, description: String): Boolean =
        invoke("share.setMetadata", ShareSheetLogic.buildSetMetadataRequest(itemId, ticket, description))
            .optBoolean("updated", false)

    suspend fun saveTags(batch: ShareBatch, state: ShareDraftState) {
        val tags = state.tags()
        if (!batch.editable || tags.isEmpty()) return
        for ((clip, captureTicket) in batch.records) {
            val ticket = checkNotNull(captureTicket)
            if (ticket in state.taggedTickets) continue
            val combined = (clip.tags + tags).distinct()
            if (combined != clip.tags) {
                invoke("share.tag", ShareSheetLogic.buildTagRequest(clip.id, ticket, combined))
                // A successful engine call consumes the ticket even when its tags already match.
                state.tagsSaved(ticket)
            }
        }
    }

    suspend fun sendToDevice(itemId: String, deviceId: String): Boolean =
        invoke(
            "workspace.sync",
            JSONObject().put("item_id", itemId).put("device_id", deviceId)
        ).optBoolean("acknowledged", false)

    suspend fun sendCircle(
        context: Context,
        batch: ShareBatch,
        targets: List<PeerInfo>,
        note: String,
        progress: CircleShareProgress = CircleShareProgress()
    ): StoredShareResult = withContext(Dispatchers.IO) {
        require(ShareSheetLogic.messageFits(note)) { "This note is too long" }
        require(!batch.teamOnly) { "This selection is for a team only." }
        val recipients = targets.filterNot { it.isSelf }.distinctBy { it.deviceId }
        require(recipients.isNotEmpty()) { "Choose a paired device." }
        val (attachments, clips) = batch.records.partition { it.item.isAttachment }
        val fileTargets = if (attachments.isEmpty()) emptyList()
        else recipients.filter { it.deviceId !in progress.skipFileOfferPeers }
        val pendingTextCount = recipients.sumOf { peer ->
            clips.count { !progress.textDelivered(peer.deviceId, it.item.id) }
        }
        val priorUnconfirmed = recipients.map { it.deviceId }.filter { it in progress.unconfirmedFilePeers }.toSet()

        if (fileTargets.isEmpty() && pendingTextCount == 0) {
            val message = if (priorUnconfirmed.isNotEmpty()) {
                formatUnconfirmedOnlyMessage(recipients, priorUnconfirmed)
            } else if (recipients.size == 1) {
                "Already sent to ${recipients.single().deviceName}"
            } else {
                "Already sent to these devices"
            }
            return@withContext StoredShareResult(
                message = message,
                offeredFilePeers = recipients.map { it.deviceId }.filter { it in progress.offeredFilePeers }.toSet(),
                unconfirmedFilePeers = priorUnconfirmed,
                localNoteSaved = progress.localNoteSaved
            )
        }

        val hasPriorProgress = progress.offeredFilePeers.isNotEmpty() ||
            progress.unconfirmedFilePeers.isNotEmpty() ||
            progress.deliveredTextByPeer.isNotEmpty()
        val hasPendingTextOutsideFileTargets = recipients.any { peer ->
            peer.deviceId !in fileTargets.map { it.deviceId } &&
                clips.any { !progress.textDelivered(peer.deviceId, it.item.id) }
        }

        // A clipboard ACK only confirms a revision. Send the originals in one offer even for
        // local-only screenshots, multiple selections and clips the recipient already knows.
        val fileOffer = if (fileTargets.isNotEmpty()) {
            val originals = attachments.flatMap { (item) ->
                try {
                    files.originals(context, item).also { check(it.isNotEmpty()) }
                } catch (e: CancellationException) {
                    throw e
                } catch (_: Exception) {
                    error("Couldn’t load the original. Download it on this phone and try again.")
                }
            }
            notEnoughSpace(context, originals)?.let(::error)
            offerFiles(
                context = context,
                targets = fileTargets,
                note = note,
                itemIds = attachments.map { it.item.id },
                throwWhenNoneStarted = !hasPriorProgress || !hasPendingTextOutsideFileTargets
            ) { checkActive ->
                SendStageManager.stageUris(context, originals, checkActive)
            }
        } else null
        if (clips.isEmpty()) {
            val offer = checkNotNull(fileOffer)
            return@withContext StoredShareResult(
                message = offer.message,
                offeredFilePeers = offer.offeredPeerIds,
                failedFilePeers = offer.failedPeerIds,
                unconfirmedFilePeers = offer.unconfirmedPeerIds + priorUnconfirmed,
                localNoteSaved = progress.localNoteSaved
            )
        }

        // workspace.sync carries no note. Only a fresh capture can save an explicit local note.
        var savedLocalNote = progress.localNoteSaved
        if (attachments.isEmpty() && batch.editable && note.isNotBlank() && !savedLocalNote) {
            for ((clip, ticket) in clips) {
                check(setMetadata(clip.id, checkNotNull(ticket), note)) { "Could not save the local note" }
            }
            savedLocalNote = true
        }
        var sent = 0
        var attempted = 0
        val deliveredByPeer = linkedMapOf<String, MutableSet<String>>()
        val unackedByPeer = linkedMapOf<String, MutableSet<String>>()
        for (peer in recipients) {
            for ((clip) in clips) {
                if (progress.textDelivered(peer.deviceId, clip.id)) continue
                attempted++
                val acknowledged = try {
                    sendToDevice(clip.id, peer.deviceId)
                } catch (e: CancellationException) {
                    throw e
                } catch (_: Exception) {
                    // Continue with the remaining clips and devices.
                    false
                }
                if (acknowledged) {
                    sent++
                    deliveredByPeer.getOrPut(peer.deviceId) { linkedSetOf() }.add(clip.id)
                } else {
                    unackedByPeer.getOrPut(peer.deviceId) { linkedSetOf() }.add(clip.id)
                }
            }
        }
        val unconfirmedPeers = fileOffer?.unconfirmedPeerIds.orEmpty() + priorUnconfirmed
        check(fileOffer != null || unconfirmedPeers.isNotEmpty() || sent > 0 || attempted == 0) {
            "No device acknowledged the clip"
        }
        val message = when {
            fileOffer != null && attempted > 0 -> "${fileOffer.message}. Confirmed $sent of $attempted text clip deliveries"
            fileOffer != null -> fileOffer.message
            unconfirmedPeers.isNotEmpty() && attempted > 0 ->
                "${formatUnconfirmedOnlyMessage(recipients, unconfirmedPeers)}. Confirmed $sent of $attempted text clip deliveries"
            unconfirmedPeers.isNotEmpty() -> formatUnconfirmedOnlyMessage(recipients, unconfirmedPeers)
            clips.size > 1 || attempted > recipients.size -> "Confirmed $sent of $attempted clip deliveries"
            recipients.size == 1 && sent == 1 -> "Sent to 1 device"
            attempted == recipients.size -> "Sent to $sent of ${recipients.size} devices"
            else -> "Confirmed $sent of $attempted clip deliveries"
        }
        StoredShareResult(
            message = message,
            unacknowledgedText = unackedByPeer.values.flatten().toSet(),
            offeredFilePeers = fileOffer?.offeredPeerIds.orEmpty(),
            failedFilePeers = fileOffer?.failedPeerIds.orEmpty(),
            unconfirmedFilePeers = unconfirmedPeers,
            deliveredTextByPeer = deliveredByPeer.mapValues { it.value.toSet() },
            unacknowledgedTextByPeer = unackedByPeer.mapValues { it.value.toSet() },
            localNoteSaved = savedLocalNote
        )
    }

    /** Sends what another app shared straight to [targets], without adding it to UniSync. */
    suspend fun sendCircle(
        context: Context,
        share: PendingShare,
        targets: List<PeerInfo>,
        note: String
    ): String = sendCircleResult(context, share, targets, note).message

    /** Structured variant of [sendCircle] for [PendingShare] that preserves per-peer partial outcomes. */
    suspend fun sendCircleResult(
        context: Context,
        share: PendingShare,
        targets: List<PeerInfo>,
        note: String,
        progress: CircleShareProgress = CircleShareProgress()
    ): StoredShareResult = withContext(Dispatchers.IO) {
        require(ShareSheetLogic.messageFits(note)) { "This note is too long" }
        val recipients = targets.filterNot { it.isSelf }.distinctBy { it.deviceId }
        require(recipients.isNotEmpty()) { "Choose a paired device." }
        val fileTargets = recipients.filter { it.deviceId !in progress.skipFileOfferPeers }
        val priorUnconfirmed = recipients.map { it.deviceId }.filter { it in progress.unconfirmedFilePeers }.toSet()
        if (fileTargets.isEmpty()) {
            val message = if (priorUnconfirmed.isNotEmpty()) {
                formatUnconfirmedOnlyMessage(recipients, priorUnconfirmed)
            } else if (recipients.size == 1) {
                "Already sent to ${recipients.single().deviceName}"
            } else {
                "Already sent to these devices"
            }
            return@withContext StoredShareResult(
                message = message,
                offeredFilePeers = recipients.map { it.deviceId }.filter { it in progress.offeredFilePeers }.toSet(),
                unconfirmedFilePeers = priorUnconfirmed
            )
        }
        check(files.awaitEngine()) { CaptureResult.UNAVAILABLE.message }
        val offer = offerFiles(context, fileTargets, note, emptyList()) { checkActive -> share.stage(context, checkActive) }
        StoredShareResult(
            message = offer.message,
            offeredFilePeers = offer.offeredPeerIds,
            failedFilePeers = offer.failedPeerIds,
            unconfirmedFilePeers = offer.unconfirmedPeerIds + priorUnconfirmed
        )
    }

    private suspend fun offerFiles(
        context: Context,
        targets: List<PeerInfo>,
        note: String,
        itemIds: List<String>,
        throwWhenNoneStarted: Boolean = true,
        stageFiles: (() -> Unit) -> StagedSendResult
    ): FileOfferResult {
        val recipients = targets.filterNot { it.isSelf }.distinctBy { it.deviceId }
        val coroutine = currentCoroutineContext()
        coroutine.ensureActive()
        val stage = stageFiles { coroutine.ensureActive() }
        val paired = try {
            coroutine.ensureActive()
            check(stage.failedCount == 0 && stage.stagedPaths.isNotEmpty() && itemIds.all(files.visible)) {
                "Could not prepare every attachment. Nothing was sent."
            }
            // A peer may have been removed while a large selection was being prepared.
            val live = checkNotNull(files.paired()) { "Could not check paired devices" }
            coroutine.ensureActive()
            live
        } catch (e: Exception) {
            SendStageManager.bindOrDiscard(stage.stageDir, emptyMap())
            throw e
        }
        // Keep the original clip identities through staging. Native code checks each Space
        // against the actual connected recipient immediately before it offers the files.
        val offers = stage.offerToRecipients(recipients.map { it.deviceId }, paired, note) { peer, paths, message ->
            files.send(peer, paths, message, itemIds)
        }
        SendStageManager.refreshTransfers(context)
        val failedIds = offers.failed.toSet()
        if (throwWhenNoneStarted) {
            check(offers.started > 0 || offers.unconfirmed > 0) {
                "Couldn’t start the transfer. Check that the receiving device is online and still paired."
            }
        }
        val message = formatFileOfferMessage(recipients, offers.startedPeers, failedIds, offers.unconfirmedPeers)
        return FileOfferResult(message, offers.startedPeers, failedIds, offers.unconfirmedPeers)
    }

    suspend fun sendMultiTeam(
        selections: Map<String, TeamShareSelection>,
        itemIds: List<String>,
        reviewVersions: Map<String, String>,
        teamMessage: String,
        undoDelaySecs: Int,
        overrideIds: Set<String>
    ): MultiTeamSubmission = ShareSheetLogic.parseSubmission(
        invoke(
            "dispatch.sendMultiTeam",
            ShareSheetLogic.buildSendMultiTeamRequest(
                selections, itemIds, reviewVersions, teamMessage, undoDelaySecs, overrideIds
            )
        )
    )

    suspend fun undoMultiTeam(undoId: String): MultiTeamSubmission =
        ShareSheetLogic.parseSubmission(invoke("dispatch.undoMultiTeam", JSONObject().put("undo_id", undoId)))

    suspend fun multiTeamResult(undoId: String): MultiTeamSubmission =
        ShareSheetLogic.parseSubmission(invoke("dispatch.multiTeamResult", JSONObject().put("undo_id", undoId)))
}

/**
 * PRO-86 Wave 2 — compact multi-team bottom share sheet.
 *
 * All three destinations are visible together on the first screen. The Clipboard
 * description, Circle note and Teams message are isolated drafts; switching destinations
 * never leaks one into another.
 *
 * Content from another app arrives as [pending] with no [batch]. Nothing is stored or sent until
 * the user presses a button for one of the destinations. A [retained] draft keeps the choices and a
 * send that is under way when the screen is recreated; it reports the result itself, not to [onDone].
 */
@Composable
internal fun ShareBottomSheet(
    title: String,
    preview: String,
    batch: ShareBatch?,
    peers: List<PeerInfo>,
    repository: ShareSheetRepository,
    onDone: (String) -> Unit,
    onDismiss: () -> Unit,
    modifier: Modifier = Modifier,
    pending: PendingShare? = null,
    retained: ShareDraft? = null,
    onPairDevice: () -> Unit
) {
    // Saving a pending share turns it into a batch. It is still the same draft.
    val payloadKey = if (pending != null) Unit else batch?.records?.map { it.item.id to it.ticket }
    key(payloadKey) {
        val scope = rememberCoroutineScope()
        val done by rememberUpdatedState(onDone)
        val own = remember(repository) { ShareDraft(scope, repository, pending?.caption.orEmpty()) { done(it) } }
        SharePayload(title, preview, batch, pending, peers, repository, onDismiss, modifier, retained ?: own, onPairDevice)
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun SharePayload(
    title: String,
    preview: String,
    batch: ShareBatch?,
    pending: PendingShare?,
    peers: List<PeerInfo>,
    repository: ShareSheetRepository,
    onDismiss: () -> Unit,
    modifier: Modifier,
    draft: ShareDraft,
    onPairDevice: () -> Unit
) {
    val colors = LocalUniSyncColors.current
    val context = LocalContext.current.applicationContext
    val state = draft.state
    val session = draft.session
    val circleSession = draft.circleSession
    var settingUpTeam by androidx.compose.runtime.saveable.rememberSaveable { mutableStateOf(false) }
    if (settingUpTeam) {
        TeamSetupDialog { settingUpTeam = false }
        return
    }
    var existingDescription by remember { mutableStateOf<String?>(null) }

    val item = batch?.records?.singleOrNull()?.item
    val editable = batch?.editable ?: true
    val deviceTargets = peers.filterNot { it.isSelf }.distinctBy { it.deviceId }
    val selectedDevices = deviceTargets.filter { it.deviceId in state.circleDeviceIds }
    val pendingUsesFiles = pending?.let {
        state.pendingCircleUsesFiles(it, batch != null, selectedDevices, deviceTargets)
    } == true
    val deviceSendSavesClip = pending != null && !pendingUsesFiles
    LaunchedEffect(item?.id) {
        if (item != null && !editable) {
            existingDescription = runCatching { repository.existingDescription(item.id) }.getOrNull()
        }
    }

    suspend fun saved(teamOnly: Boolean = false): ShareBatch {
        val target = batch ?: checkNotNull(pending?.save?.invoke(teamOnly)) {
            "Added to UniSync. Send verification codes one at a time from the app."
        }
        repository.saveTags(target, state)
        return target
    }

    fun send(action: suspend () -> String) {
        if (state.busy) return
        state.beginSend()
        draft.scope.launch {
            try {
                val message = action()
                state.stop(null)
                draft.onDone(message)
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) {
                state.stop(e.message ?: "Could not share this clip")
            }
        }
    }

    val sheetState = rememberModalBottomSheetState(
        skipPartiallyExpanded = true,
        confirmValueChange = { it != SheetValue.Hidden || !state.busy }
    )
    ModalBottomSheet(
        onDismissRequest = { if (!state.busy) onDismiss() },
        sheetState = sheetState,
        properties = ModalBottomSheetProperties(shouldDismissOnBackPress = !state.busy),
        modifier = modifier,
        containerColor = colors.surface.base,
        contentColor = colors.text.primary
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .imePadding()
                .verticalScroll(rememberScrollState())
                .padding(horizontal = 16.dp)
                .padding(bottom = 28.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp)
        ) {
            Text("Share", Modifier.asHeading(), style = MaterialTheme.typography.titleLarge, fontWeight = FontWeight.SemiBold)

            UniSyncCard(containerColor = colors.surface.recess, borderColor = colors.border.subtle) {
                Text(
                    title,
                    style = MaterialTheme.typography.titleSmall,
                    fontWeight = FontWeight.SemiBold,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis
                )
                if (preview.isNotBlank() && preview != title) {
                    Text(
                        preview,
                        style = MaterialTheme.typography.bodySmall,
                        color = colors.text.secondary,
                        maxLines = 2,
                        overflow = TextOverflow.Ellipsis
                    )
                }
            }

            Row(Modifier.horizontalScroll(rememberScrollState()), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                val destinations = when {
                    batch?.teamOnly == true -> listOf(ShareDestination.TEAMS)
                    pending != null -> ShareDestination.entries
                    else -> listOf(ShareDestination.CIRCLE, ShareDestination.TEAMS)
                }
                destinations.forEach { destination ->
                    val selected = state.destination == destination
                    FilterChip(
                        selected = selected,
                        enabled = !state.busy,
                        onClick = {
                            state.destination = destination
                            state.error = null
                            state.notice = null
                        },
                        modifier = Modifier.heightIn(min = 48.dp),
                        label = { Text(destination.label) },
                        colors = FilterChipDefaults.filterChipColors(
                            selectedContainerColor = colors.accent.subtle,
                            selectedLabelColor = colors.accent.fg
                        ),
                        border = FilterChipDefaults.filterChipBorder(
                            enabled = !state.busy,
                            selected = selected,
                            selectedBorderColor = colors.accent.border
                        )
                    )
                }
            }

            state.error?.let {
                Text(it, Modifier.announced(), style = MaterialTheme.typography.bodySmall, color = colors.status.danger.fg)
            } ?: state.notice?.let {
                Text(it, Modifier.announced(), style = MaterialTheme.typography.bodySmall, color = colors.text.secondary)
            }

            val canEnterTags = editable && when (state.destination) {
                ShareDestination.CLIPBOARD -> true
                ShareDestination.CIRCLE -> deviceSendSavesClip
                ShareDestination.TEAMS -> batch == null
            }
            if (canEnterTags) {
                OutlinedTextField(
                    value = state.tagsText,
                    onValueChange = { state.tagsText = it },
                    label = { Text("Local tags (comma separated)") },
                    singleLine = true,
                    enabled = !state.busy && state.taggedTickets.isEmpty(),
                    modifier = Modifier.fillMaxWidth()
                )
            } else if (state.destination == ShareDestination.CIRCLE && pending != null && state.tags().isNotEmpty()) {
                Text("Tags apply only to clips saved in UniSync.", color = colors.text.secondary)
            }

            when (state.destination) {
                ShareDestination.CLIPBOARD -> ClipboardDestination(
                    state = state,
                    editable = editable || pending != null,
                    existingDescription = existingDescription,
                    busy = state.busy,
                    onSave = {
                        send {
                            val target = saved()
                            if (!target.editable) return@send "Already in UniSync. Its description and tags are unchanged."
                            for ((clip, ticket) in target.records) {
                                checkNotNull(ticket)
                                check(repository.setMetadata(clip.id, ticket, state.clipboardDescription)) {
                                    "Could not save the clipboard description"
                                }
                            }
                            "Saved to clipboard"
                        }
                    }
                )

                ShareDestination.CIRCLE -> CircleDestination(
                    state = state,
                    peers = deviceTargets,
                    busy = state.busy,
                    attachment = pending?.attachments?.isNotEmpty() == true || batch?.records?.any { it.item.isAttachment } == true,
                    canSaveLocalNote = editable,
                    unsavedText = batch == null && pending?.attachments?.isEmpty() == true,
                    textFile = pending?.attachments?.isEmpty() == true && pendingUsesFiles,
                    progress = circleSession.progress,
                    pendingTextByPeer = circleSession.lastResult?.unacknowledgedTextByPeer.orEmpty(),
                    onPairDevice = onPairDevice,
                    onSend = { targets ->
                        val sharedAsFile = pending?.takeIf {
                            state.pendingCircleUsesFiles(it, batch != null, targets, deviceTargets)
                        }
                        circleSession.send { progress ->
                            if (sharedAsFile != null) {
                                state.keepPendingCircleFileRoute()
                                repository.sendCircleResult(context, sharedAsFile, targets, state.circleNote, progress)
                            } else {
                                repository.sendCircle(context, saved(), targets, state.circleNote, progress)
                            }
                        }
                    }
                )

                ShareDestination.TEAMS -> if (batch != null) {
                    TeamsDestination(
                        state = state,
                        itemIds = batch.itemIds,
                        repository = repository,
                        session = session,
                        onSetUpTeam = { settingUpTeam = true }
                    )
                } else {
                    UnsavedTeamsDestination(state, repository, onSetUpTeam = { settingUpTeam = true }) {
                        state.beginSend()
                        state.sendAfterReview = true
                        draft.scope.launch {
                            val failure = runCatching { saved(teamOnly = true) }.exceptionOrNull()?.message
                            if (failure != null) state.sendAfterReview = false
                            state.stop(failure)
                        }
                    }
                }
            }
        }
    }
}

@Composable
private fun ClipboardDestination(
    state: ShareDraftState,
    editable: Boolean,
    existingDescription: String?,
    busy: Boolean,
    onSave: () -> Unit
) {
    val colors = LocalUniSyncColors.current
    Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
        ShareTextField(
            text = if (editable) state.clipboardDescription else existingDescription ?: "",
            onChange = { if (editable) state.clipboardDescription = it },
            label = "Description (optional)",
            enabled = editable && !busy
        )
        if (!editable) {
            Text(
                "Description is captured at share time for new items.",
                style = MaterialTheme.typography.bodySmall,
                color = colors.text.secondary
            )
        }
        if (editable) {
            Button(
                onClick = onSave,
                enabled = !busy && ShareSheetLogic.messageFits(state.clipboardDescription),
                modifier = Modifier.fillMaxWidth()
            ) {
                if (busy) {
                    CircularProgressIndicator(modifier = Modifier.size(18.dp), strokeWidth = 2.dp)
                } else {
                    Text("Save to clipboard")
                }
            }
        }
    }
}

@Composable
private fun CircleDestination(
    state: ShareDraftState,
    peers: List<PeerInfo>,
    busy: Boolean,
    attachment: Boolean,
    canSaveLocalNote: Boolean,
    unsavedText: Boolean,
    textFile: Boolean,
    progress: CircleShareProgress,
    pendingTextByPeer: Map<String, Set<String>>,
    onPairDevice: () -> Unit,
    onSend: (List<PeerInfo>) -> Unit
) {
    val colors = LocalUniSyncColors.current
    val selectedPeers = peers.filter { it.deviceId in state.circleDeviceIds }
    val transfer = attachment || textFile
    Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
        if (peers.isEmpty()) {
            Text(
                "Pair another device to share clips with it.",
                style = MaterialTheme.typography.bodySmall,
                color = colors.text.secondary
            )
            TextButton(onClick = onPairDevice, enabled = !busy) { Text("Pair a device") }
        } else {
            ShareCheckRow(
                label = "Select all",
                checked = state.circleDeviceIds.containsAll(peers.map { it.deviceId }),
                enabled = !busy,
                onToggle = { state.selectAllCircleDevices(peers.map { it.deviceId }) },
                emphasised = true
            )
            for (peer in peers) key(peer.deviceId) {
                val hasPendingText = pendingTextByPeer[peer.deviceId]?.isNotEmpty() == true
                val detail = when {
                    peer.deviceId in progress.offeredFilePeers && hasPendingText -> "Files offered · text pending"
                    peer.deviceId in progress.offeredFilePeers -> "Offered"
                    peer.deviceId in progress.unconfirmedFilePeers && hasPendingText -> "Check Transfers · text pending"
                    peer.deviceId in progress.unconfirmedFilePeers -> "Check Transfers"
                    peer.connected -> "Online"
                    else -> "Offline"
                }
                val detailColor = when {
                    peer.deviceId in progress.unconfirmedFilePeers -> colors.status.warning.fg
                    peer.deviceId in progress.offeredFilePeers && !hasPendingText -> colors.status.success.fg
                    peer.connected -> colors.status.success.fg
                    else -> colors.text.secondary
                }
                ShareCheckRow(
                    label = peer.deviceName,
                    checked = peer.deviceId in state.circleDeviceIds,
                    enabled = !busy,
                    onToggle = { state.toggleCircleDevice(peer.deviceId) },
                    detail = detail,
                    detailColor = detailColor
                )
            }
        }
        if (transfer || canSaveLocalNote) {
            ShareTextField(
                text = state.circleNote,
                onChange = { state.circleNote = it },
                label = if (transfer) "Transfer note (optional)" else "Local description (optional)",
                enabled = !busy
            )
        }
        if (attachment && peers.isNotEmpty()) {
            Text(
                "Original files go only to the devices you choose. Accept the offer in Transfers on the receiving device.",
                style = MaterialTheme.typography.bodySmall,
                color = colors.text.secondary
            )
        } else if (peers.isNotEmpty()) {
            Text(
                when {
                    textFile && state.pendingCircleFileChosen -> "Sent as a text file, only to the devices you choose."
                    textFile -> "Sent as a text file, only to the devices you choose. Choose all of them to sync it as a clip instead."
                    unsavedText -> "This saves the text to UniSync, which syncs it with all your devices. A description is saved on this phone only."
                    canSaveLocalNote -> "A description is saved on this phone only. Devices receive just the clip."
                    else -> "Devices receive the clip without a note."
                },
                style = MaterialTheme.typography.bodySmall,
                color = colors.text.secondary
            )
        }
        Button(
            onClick = { onSend(selectedPeers) },
            enabled = !busy && selectedPeers.isNotEmpty() && ShareSheetLogic.messageFits(state.circleNote),
            modifier = Modifier.fillMaxWidth()
        ) {
            if (busy) {
                CircularProgressIndicator(modifier = Modifier.size(18.dp), strokeWidth = 2.dp)
            } else {
                Text(
                    when (selectedPeers.size) {
                        0 -> "Send"
                        1 -> "Send to 1 device"
                        else -> "Send to ${selectedPeers.size} devices"
                    }
                )
            }
        }
    }
}

@Composable
private fun ShareTextField(text: String, onChange: (String) -> Unit, label: String, enabled: Boolean) {
    val bytes = ShareSheetLogic.messageBytes(text)
    OutlinedTextField(
        value = text,
        onValueChange = onChange,
        label = { Text(label) },
        minLines = 2,
        enabled = enabled,
        isError = bytes > ShareSheetLogic.MAX_MESSAGE_BYTES,
        // Counted in bytes, so say how close it is instead of a character count.
        supportingText = if (bytes * 10 < ShareSheetLogic.MAX_MESSAGE_BYTES * 9) null else {
            { Text(if (bytes > ShareSheetLogic.MAX_MESSAGE_BYTES) "Too long. Shorten it to send." else "Almost at the limit") }
        },
        modifier = Modifier.fillMaxWidth()
    )
}

@Composable
private fun TeamsDestination(
    state: ShareDraftState,
    itemIds: List<String>,
    repository: ShareSheetRepository,
    session: TeamShareSession,
    onSetUpTeam: () -> Unit
) {
    val colors = LocalUniSyncColors.current
    var attempt by remember { mutableIntStateOf(0) }
    var review by remember(itemIds, attempt) { mutableStateOf<TeamShareReview?>(null) }
    var loadError by remember(itemIds, attempt) { mutableStateOf<String?>(null) }
    LaunchedEffect(itemIds, attempt) {
        try {
            review = repository.review(itemIds)
        } catch (e: CancellationException) {
            throw e
        } catch (e: Exception) {
            loadError = e.message ?: "Could not review this share."
        }
    }
    val ready = review
    if (loadError != null) {
        Text(loadError.orEmpty(), color = colors.status.warning.fg)
        TextButton(onClick = { attempt++ }) { Text("Retry review") }
        return
    }
    if (ready == null || !ready.reviewVersions.keys.containsAll(itemIds)) {
        LinearProgressIndicator(Modifier.fillMaxWidth())
        Text("Checking recipients and looking for private details…", Modifier.announced())
        return
    }
    val busy = state.busy
    val rosters = ready.rosters
    val selfUserId = ready.selfUserId
    val recipientCount = ShareSheetLogic.recipientCount(state.teamSelections, rosters, selfUserId)
    var approvedTargets by remember(ready, state.teamSelections) {
        mutableStateOf<Map<String, TeamShareSelection>?>(null)
    }
    val acknowledged = approvedTargets == state.teamSelections
    LaunchedEffect(ready) {
        if (!state.sendAfterReview) return@LaunchedEffect
        state.sendAfterReview = false
        if (ready.warnings.isEmpty() && ready.validTargets(state.teamSelections) && recipientCount > 0) {
            session.send(itemIds, ready, null)
        } else {
            state.notice = "UniSync found something to review. It was not sent. Check the details, then press Send."
        }
    }

    Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
        if (state.pendingUndoId != null) {
            LinearProgressIndicator(modifier = Modifier.fillMaxWidth())
            Row(verticalAlignment = Alignment.CenterVertically) {
                Text(
                    when {
                        state.undoClosed -> "Undo window closed — finishing send…"
                        state.undoing -> "Checking Undo…"
                        else -> "Sending to $recipientCount recipients…"
                    },
                    style = MaterialTheme.typography.bodyMedium,
                    modifier = Modifier.weight(1f).announced()
                )
                if (!state.undoClosed) {
                    TextButton(enabled = !state.undoing, onClick = session::undo) { Text("Undo") }
                }
            }
            return@Column
        }

        state.teamResults.forEach { result ->
            val name = rosters.firstOrNull { it.id == result.teamId }?.name ?: result.teamId ?: "Unknown team"
            Text(
                listOfNotNull(name, result.status, result.error).joinToString(" · "),
                Modifier.announced(),
                color = if (result.submitted) colors.status.success.fg else colors.status.danger.fg
            )
        }
        if (state.teamResults.isNotEmpty() || state.error != null) {
            TextButton(enabled = !busy, onClick = { attempt++ }) { Text("Refresh review") }
        }
        if (rosters.isEmpty()) {
            Text(
                "No teams yet.",
                style = MaterialTheme.typography.bodySmall,
                color = colors.text.secondary
            )
            TextButton(onClick = onSetUpTeam, enabled = !busy) { Text("Create or join a team") }
        } else {
            rosters.forEach { roster ->
                TeamShareRow(
                    roster = roster,
                    selfUserId = selfUserId,
                    selection = state.teamSelections[roster.id] ?: TeamShareSelection(),
                    expanded = roster.id in state.expandedTeamIds,
                    enabled = !busy && ShareSheetLogic.receivers(roster, selfUserId).isNotEmpty(),
                    onToggleExpanded = { state.toggleTeamExpanded(roster.id) },
                    onToggleWholeTeam = { state.toggleWholeTeam(roster.id) },
                    onToggleMember = { userId -> state.toggleTeamMember(roster.id, userId) }
                )
            }
        }

        SettingsDivider()
        Text(
            when (recipientCount) {
                0 -> "No recipients selected"
                1 -> "1 recipient"
                else -> "$recipientCount recipients"
            },
            style = MaterialTheme.typography.bodyMedium,
            fontWeight = FontWeight.SemiBold,
            color = if (recipientCount > 0) colors.accent.fg else colors.text.secondary
        )

        ShareTextField(
            text = state.teamMessage,
            onChange = { state.teamMessage = it },
            label = "Message (optional)",
            enabled = !busy
        )

        Row(
            modifier = Modifier.horizontalScroll(rememberScrollState()),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(8.dp)
        ) {
            Text("Undo window", style = MaterialTheme.typography.bodySmall, color = colors.text.secondary)
            ShareSheetLogic.UNDO_DELAY_OPTIONS.forEach { secs ->
                FilterChip(
                    selected = state.undoDelaySecs == secs,
                    onClick = { state.undoDelaySecs = secs },
                    label = { Text(if (secs == 0) "Off" else "${secs}s") },
                    enabled = !busy
                )
            }
        }

        if (ready.warnings.isNotEmpty()) {
            Text("Safety check", style = MaterialTheme.typography.titleSmall)
            ready.warnings.forEach { Text(it, color = colors.status.warning.fg) }
            FilterChip(
                selected = acknowledged,
                enabled = !busy && recipientCount > 0,
                onClick = { approvedTargets = if (acknowledged) null else state.teamSelections },
                label = { Text(if (acknowledged) "Reviewed for these recipients" else "I understand and approve sharing") }
            )
        }
        val targetsValid = ready.validTargets(state.teamSelections)
        if (!targetsValid) {
            Text("Recipient list changed. Review your selection.", color = colors.status.warning.fg)
            TextButton(enabled = !busy, onClick = { state.teamSelections = emptyMap() }) { Text("Clear selection") }
        }
        Button(
            onClick = { session.send(itemIds, ready, approvedTargets) },
            enabled = !busy && recipientCount > 0 && targetsValid &&
                ShareSheetLogic.messageFits(state.teamMessage) && (ready.warnings.isEmpty() || acknowledged),
            modifier = Modifier.fillMaxWidth()
        ) {
            if (busy) {
                CircularProgressIndicator(modifier = Modifier.size(18.dp), strokeWidth = 2.dp)
            } else {
                Text(
                    when (recipientCount) {
                        0 -> "Send"
                        1 -> "Send to 1 recipient"
                        else -> "Send to $recipientCount recipients"
                    }
                )
            }
        }
    }
}
