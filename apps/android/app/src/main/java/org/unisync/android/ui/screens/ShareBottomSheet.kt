package org.unisync.android.ui.screens

import android.content.Context
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Button
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.FilterChip
import androidx.compose.material3.FilterChipDefaults
import androidx.compose.material3.Icon
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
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
import androidx.compose.ui.draw.rotate
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.json.JSONObject
import org.unisync.android.clipboard.CaptureResult
import org.unisync.android.clipboard.ClipboardFiles
import org.unisync.android.clipboard.SendStageManager
import org.unisync.android.clipboard.ShareBatch
import org.unisync.android.clipboard.StagedSendResult
import org.unisync.android.clipboard.offerToRecipients
import org.unisync.android.service.UniSyncForegroundService
import org.unisync.android.ui.components.asHeading
import org.unisync.android.ui.state.PendingShare
import org.unisync.android.ui.state.stageAttachments
import org.unisync.android.nativebridge.PeerInfo
import org.unisync.android.nativebridge.UniSyncBridge
import org.unisync.android.ui.components.SettingsDivider
import org.unisync.android.ui.components.UniSyncCard
import org.unisync.android.ui.components.UniSyncIcons
import org.unisync.android.ui.components.PillStyle
import org.unisync.android.ui.components.UniSyncPill
import org.unisync.android.ui.theme.LocalUniSyncColors

private val DefaultShareTransport = WorkspaceTransport { operation, args ->
    UniSyncBridge.workspace(operation, args)
}

/** Thin repository over the share/dispatch FFI surface (REMOTE_AND_SHARE.md). */
internal class ShareSheetRepository(
    private val transport: WorkspaceTransport = DefaultShareTransport
) {
    private val dispatch = TeamDispatchRepository(transport)

    private suspend fun invoke(operation: String, args: JSONObject = JSONObject()): JSONObject =
        withContext(Dispatchers.IO) { transport.call(operation, args) }

    suspend fun review(itemIds: List<String>): TeamShareReview {
        val clips = loadSharedItems(itemIds)
        val screen = dispatch.screenItems(itemIds, DispatchTargetSpace.WORK)
        return ShareSheetLogic.review(itemIds, clips, screen, dispatch.listTeams())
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

    suspend fun tag(itemId: String, ticket: String, tags: List<String>): Boolean =
        invoke("share.tag", ShareSheetLogic.buildTagRequest(itemId, ticket, tags))
            .optBoolean("updated", false)

    suspend fun sendToDevice(itemId: String, deviceId: String): Boolean =
        invoke(
            "workspace.sync",
            JSONObject().put("item_id", itemId).put("device_id", deviceId)
        ).optBoolean("acknowledged", false)

    suspend fun sendCircle(
        context: Context,
        batch: ShareBatch,
        targets: List<PeerInfo>,
        note: String
    ): String = withContext(Dispatchers.IO) {
        require(ShareSheetLogic.messageFits(note)) { "This note is too long" }
        val item = batch.records.singleOrNull()?.item
        if (item?.isAttachment == true) {
            // Resolve the scoped record, then keep transfer-owned copies until Rust finishes.
            val files = ClipboardFiles.get(context, item)
            return@withContext offerFiles(context, targets, note, { UniSyncBridge.visibleInWorkspace(item.id) }) {
                SendStageManager.stageUris(context, files.map { it.uri(context) })
            }
        }

        // workspace.sync carries no note. Only a fresh capture can save an explicit local note.
        if (batch.editable && note.isNotBlank()) {
            for ((clip, ticket) in batch.records) {
                check(setMetadata(clip.id, checkNotNull(ticket), note)) { "Could not save the local note" }
            }
        }
        var sent = 0
        for (peer in targets) {
            for (id in batch.itemIds) {
                try {
                    if (sendToDevice(id, peer.deviceId)) sent++
                } catch (e: CancellationException) {
                    throw e
                } catch (_: Exception) {
                    // Continue with the remaining clips and devices.
                }
            }
        }
        check(sent > 0) { "No device acknowledged the clip" }
        if (batch.itemIds.size > 1) {
            "Confirmed $sent of ${batch.itemIds.size * targets.size} clip deliveries"
        } else if (targets.size == 1) "Sent to 1 device" else "Sent to $sent of ${targets.size} devices"
    }

    /** Sends files another app shared straight to [targets], without adding them to UniSync. */
    suspend fun sendCircle(
        context: Context,
        share: PendingShare,
        targets: List<PeerInfo>,
        note: String
    ): String = withContext(Dispatchers.IO) {
        require(ShareSheetLogic.messageFits(note)) { "This note is too long" }
        check(UniSyncForegroundService.awaitEngine()) { CaptureResult.UNAVAILABLE.message }
        offerFiles(context, targets, note, { true }) { share.stageAttachments(context) }
    }

    private suspend fun offerFiles(
        context: Context,
        targets: List<PeerInfo>,
        note: String,
        stillAvailable: () -> Boolean,
        stageFiles: () -> StagedSendResult
    ): String {
        val paired = checkNotNull(UniSyncBridge.getStatus()?.peers) { "Could not check paired devices" }
        val stage = stageFiles()
        if (stage.failedCount != 0 || stage.stagedPaths.isEmpty() || !stillAvailable()) {
            SendStageManager.bindOrDiscard(stage.stageDir, emptyMap())
            error("Could not prepare every attachment. Nothing was sent.")
        }
        val offers = stage.offerToRecipients(targets.map { it.deviceId }, paired, note, UniSyncBridge::sendFiles)
        SendStageManager.refreshTransfers(context)
        check(offers.started > 0 || offers.unconfirmed > 0) { "Could not start the transfer" }
        return buildList {
            if (offers.started > 0) add("Started sending to ${offers.started} of ${targets.size} devices")
            if (offers.unconfirmed > 0) add("Check recent transfers before retrying")
        }.joinToString(". ")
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
 * the user presses a button for one of the destinations.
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
    pending: PendingShare? = null
) {
    // Saving a pending share turns it into a batch. It is still the same draft.
    val payloadKey = if (pending != null) Unit else batch?.records?.map { it.item.id to it.ticket }
    val state = remember(payloadKey) { ShareDraftState(pending?.caption.orEmpty()) }
    key(payloadKey) {
        SharePayload(title, preview, batch, pending, peers, repository, onDone, onDismiss, modifier, state)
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
    onDone: (String) -> Unit,
    onDismiss: () -> Unit,
    modifier: Modifier,
    state: ShareDraftState
) {
    val colors = LocalUniSyncColors.current
    val context = LocalContext.current.applicationContext
    val scope = rememberCoroutineScope()
    val done by rememberUpdatedState(onDone)
    val session = remember(repository, state) { TeamShareSession(scope, repository, state) { done(it) } }
    var existingDescription by remember { mutableStateOf<String?>(null) }

    val item = batch?.records?.singleOrNull()?.item
    val editable = batch?.editable ?: true
    LaunchedEffect(item?.id) {
        if (item != null && !editable) {
            existingDescription = runCatching { repository.existingDescription(item.id) }.getOrNull()
        }
    }

    suspend fun saved(): ShareBatch = batch ?: checkNotNull(pending?.save?.invoke()) {
        "Added to UniSync. Send verification codes one at a time from the app."
    }

    fun send(action: suspend () -> String) {
        if (state.busy) return
        state.beginSend()
        scope.launch {
            try {
                val message = action()
                state.stop(null)
                done(message)
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) {
                state.stop(e.message ?: "Could not share this clip")
            }
        }
    }

    ModalBottomSheet(onDismissRequest = onDismiss, modifier = modifier) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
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

            // Three destinations, visible together on the first screen.
            Row(Modifier.horizontalScroll(rememberScrollState()), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                ShareDestination.entries.forEach { destination ->
                    FilterChip(
                        selected = state.destination == destination,
                        enabled = !state.busy,
                        onClick = {
                            state.destination = destination
                            state.error = null
                            state.notice = null
                        },
                        label = { Text(destination.label) },
                        colors = FilterChipDefaults.filterChipColors(
                            selectedContainerColor = colors.accent.subtle,
                            selectedLabelColor = colors.accent.fg
                        )
                    )
                }
            }

            state.error?.let {
                Text(it, style = MaterialTheme.typography.bodySmall, color = colors.status.danger.fg)
            } ?: state.notice?.let {
                Text(it, style = MaterialTheme.typography.bodySmall, color = colors.text.secondary)
            }

            when (state.destination) {
                ShareDestination.CLIPBOARD -> ClipboardDestination(
                    state = state,
                    editable = editable || pending != null,
                    existingDescription = existingDescription,
                    busy = state.busy,
                    onSave = {
                        send {
                            val tags = state.tags()
                            val target = batch ?: pending?.save?.invoke() ?: return@send "Added to UniSync"
                            if (!target.editable) return@send "Already in UniSync. Its description and tags are unchanged."
                            for ((clip, ticket) in target.records) {
                                checkNotNull(ticket)
                                check(repository.setMetadata(clip.id, ticket, state.clipboardDescription)) {
                                    "Could not save the clipboard description"
                                }
                                if (tags.isNotEmpty()) check(repository.tag(clip.id, ticket, tags)) { "Could not save tags" }
                            }
                            "Saved to clipboard"
                        }
                    }
                )

                ShareDestination.CIRCLE -> CircleDestination(
                    state = state,
                    peers = peers.filterNot { it.isSelf },
                    busy = state.busy,
                    attachment = pending?.attachments?.isNotEmpty() ?: (item?.isAttachment == true),
                    canSaveLocalNote = editable,
                    onSend = { targets ->
                        send {
                            if (pending != null && pending.attachments.isNotEmpty()) {
                                repository.sendCircle(context, pending, targets, state.circleNote)
                            } else {
                                repository.sendCircle(context, saved(), targets, state.circleNote)
                            }
                        }
                    }
                )

                ShareDestination.TEAMS -> if (batch != null) {
                    TeamsDestination(
                        state = state,
                        itemIds = batch.itemIds,
                        repository = repository,
                        session = session
                    )
                } else {
                    // The team checks work on a stored clip, so storing it is the user's choice.
                    Text(
                        "This is added to UniSync before it is checked for your teams.",
                        style = MaterialTheme.typography.bodySmall,
                        color = colors.text.secondary
                    )
                    Button(
                        onClick = {
                            state.beginSend()
                            scope.launch {
                                state.stop(runCatching { saved() }.exceptionOrNull()?.message)
                            }
                        },
                        enabled = !state.busy,
                        modifier = Modifier.fillMaxWidth()
                    ) { Text(if (state.busy) "Adding…" else "Add and choose teams") }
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
        OutlinedTextField(
            value = state.tagsText,
            onValueChange = { state.tagsText = it },
            label = { Text("Tags (comma separated)") },
            singleLine = true,
            enabled = editable && !busy,
            modifier = Modifier.fillMaxWidth()
        )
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
                    Text("Save to Clipboard")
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
    onSend: (List<PeerInfo>) -> Unit
) {
    val colors = LocalUniSyncColors.current
    Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
        if (peers.isEmpty()) {
            Text(
                "No paired devices. Pair a device from Settings to share here.",
                style = MaterialTheme.typography.bodySmall,
                color = colors.text.secondary
            )
        } else {
            Row(
                verticalAlignment = Alignment.CenterVertically,
                modifier = Modifier
                    .fillMaxWidth()
                    .clickable(enabled = !busy) { state.selectAllCircleDevices(peers.map { it.deviceId }) }
                    .padding(vertical = 4.dp)
            ) {
                Text(
                    "Select All",
                    style = MaterialTheme.typography.titleSmall,
                    fontWeight = FontWeight.SemiBold,
                    modifier = Modifier.weight(1f)
                )
                if (state.circleDeviceIds.containsAll(peers.map { it.deviceId })) {
                    Icon(UniSyncIcons.Check, contentDescription = null, tint = colors.accent.fg)
                }
            }
            peers.forEach { peer ->
                val selected = peer.deviceId in state.circleDeviceIds
                Row(
                    verticalAlignment = Alignment.CenterVertically,
                    modifier = Modifier
                        .fillMaxWidth()
                        .clickable(enabled = !busy) { state.toggleCircleDevice(peer.deviceId) }
                        .padding(vertical = 4.dp)
                ) {
                    Column(modifier = Modifier.weight(1f)) {
                        Text(peer.deviceName, style = MaterialTheme.typography.bodyLarge)
                        Text(
                            if (peer.connected) "Online" else "Offline",
                            style = MaterialTheme.typography.bodySmall,
                            color = if (peer.connected) colors.status.success.fg else colors.text.secondary
                        )
                    }
                    if (selected) {
                        Icon(UniSyncIcons.Check, contentDescription = null, tint = colors.accent.fg)
                    }
                }
            }
        }
        if (attachment || canSaveLocalNote) {
            ShareTextField(
                text = state.circleNote,
                onChange = { state.circleNote = it },
                label = if (attachment) "Transfer note (optional)" else "Local description (optional)",
                enabled = !busy
            )
        }
        if (!attachment) {
            Text(
                if (canSaveLocalNote) "A description is saved on this phone only. Devices receive just the clip."
                else "Devices receive the clip without a note.",
                style = MaterialTheme.typography.bodySmall,
                color = colors.text.secondary
            )
        }
        val selectedPeers = peers.filter { it.deviceId in state.circleDeviceIds }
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
    session: TeamShareSession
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
        Text("Checking recipients and looking for private details…")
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
                    modifier = Modifier.weight(1f)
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
                color = if (result.submitted) colors.status.success.fg else colors.status.danger.fg
            )
        }
        if (state.teamResults.isNotEmpty() || state.error != null) {
            TextButton(enabled = !busy, onClick = { attempt++ }) { Text("Refresh review") }
        }
        if (rosters.isEmpty()) {
            Text(
                "No teams yet. Create a team from the Quick Shelf to share here.",
                style = MaterialTheme.typography.bodySmall,
                color = colors.text.secondary
            )
        } else {
            rosters.forEach { roster ->
                TeamShareRow(
                    roster = roster,
                    selfUserId = selfUserId,
                    selection = state.teamSelections[roster.id] ?: TeamShareSelection(),
                    expanded = roster.id in state.expandedTeamIds,
                    enabled = !busy && TeamDispatchLogic.nonSelfMembers(roster, selfUserId).isNotEmpty(),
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

/** One team row with its inline expandable member list directly beneath — no nested card. */
@Composable
private fun TeamShareRow(
    roster: TeamRoster,
    selfUserId: String?,
    selection: TeamShareSelection,
    expanded: Boolean,
    enabled: Boolean,
    onToggleExpanded: () -> Unit,
    onToggleWholeTeam: () -> Unit,
    onToggleMember: (String) -> Unit
) {
    val colors = LocalUniSyncColors.current
    val members = TeamDispatchLogic.nonSelfMembers(roster, selfUserId)
    Column(modifier = Modifier.fillMaxWidth()) {
        Row(
            verticalAlignment = Alignment.CenterVertically,
            modifier = Modifier
                .fillMaxWidth()
                .clickable(enabled = enabled, onClick = onToggleExpanded)
                .padding(vertical = 6.dp)
        ) {
            Column(modifier = Modifier.weight(1f)) {
                Text(roster.name, style = MaterialTheme.typography.titleSmall, fontWeight = FontWeight.SemiBold)
                Text(
                    when {
                        selection.allMembers -> "Whole team"
                        selection.userIds.isNotEmpty() -> "${selection.userIds.size} selected"
                        else -> "${members.size} members"
                    },
                    style = MaterialTheme.typography.bodySmall,
                    color = if (selection.isEmpty) colors.text.secondary else colors.accent.fg
                )
            }
            UniSyncPill(
                text = if (selection.allMembers) "Team" else "All",
                style = if (selection.allMembers) PillStyle.ACCENT else PillStyle.NEUTRAL,
                modifier = Modifier.clickable(enabled = enabled, onClick = onToggleWholeTeam)
            )
            Spacer(modifier = Modifier.width(4.dp))
            Icon(
                imageVector = UniSyncIcons.Expand,
                contentDescription = if (expanded) "Collapse" else "Expand",
                tint = colors.text.secondary,
                modifier = Modifier.rotate(if (expanded) 180f else 0f)
            )
        }
        if (expanded) {
            members.forEach { member ->
                val selected = selection.allMembers || member.id in selection.userIds
                Row(
                    verticalAlignment = Alignment.CenterVertically,
                    modifier = Modifier
                        .fillMaxWidth()
                        .clickable(enabled = enabled) { onToggleMember(member.id) }
                        .padding(start = 12.dp, top = 3.dp, bottom = 3.dp)
                ) {
                    Column(modifier = Modifier.weight(1f)) {
                        Text(member.name, style = MaterialTheme.typography.bodyMedium)
                        val online = member.devices.count { it.online }
                        Text(
                            "$online of ${member.devices.size} devices online",
                            style = MaterialTheme.typography.bodySmall,
                            color = colors.text.secondary
                        )
                    }
                    if (selected) {
                        Icon(
                            UniSyncIcons.Check,
                            contentDescription = null,
                            tint = if (selection.allMembers) colors.text.secondary else colors.accent.fg
                        )
                    }
                }
            }
        }
    }
}
