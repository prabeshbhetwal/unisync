package org.unisync.android.ui.screens

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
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
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.rotate
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.json.JSONObject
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

    suspend fun listTeams(): List<TeamRoster> = dispatch.listTeams()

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

    suspend fun sendMultiTeam(
        selections: Map<String, TeamShareSelection>,
        itemIds: List<String>,
        reviewVersions: Map<String, String>,
        teamMessage: String,
        undoDelaySecs: Int
    ): MultiTeamSubmission = ShareSheetLogic.parseSubmission(
        invoke(
            "dispatch.sendMultiTeam",
            ShareSheetLogic.buildSendMultiTeamRequest(selections, itemIds, reviewVersions, teamMessage, undoDelaySecs)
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
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun ShareBottomSheet(
    title: String,
    preview: String,
    itemIds: List<String>,
    captureTicket: String?,
    peers: List<PeerInfo>,
    repository: ShareSheetRepository,
    onDone: (String) -> Unit,
    onDismiss: () -> Unit,
    modifier: Modifier = Modifier,
    state: ShareDraftState = remember { ShareDraftState() }
) {
    val colors = LocalUniSyncColors.current
    val scope = rememberCoroutineScope()

    var rosters by remember { mutableStateOf<List<TeamRoster>>(emptyList()) }
    var selfUserId by remember { mutableStateOf<String?>(null) }
    var reviewVersions by remember { mutableStateOf<Map<String, String>>(emptyMap()) }
    var existingDescription by remember { mutableStateOf<String?>(null) }
    var busy by remember { mutableStateOf(false) }
    var error by remember { mutableStateOf<String?>(null) }
    var pendingUndoId by remember { mutableStateOf<String?>(null) }

    LaunchedEffect(itemIds) {
        runCatching { repository.listTeams() }.onSuccess { rosters = it }
        runCatching { repository.loadSharedItems(itemIds) }.onSuccess { result ->
            selfUserId = result.localUserId.takeIf { it.isNotBlank() }
            reviewVersions = result.clips.mapNotNull { clip ->
                clip.reviewVersion?.let { clip.id to it }
            }.toMap()
        }
        if (captureTicket == null && itemIds.size == 1) {
            runCatching { repository.existingDescription(itemIds.first()) }
                .onSuccess { existingDescription = it }
        }
    }

    fun finish(message: String) {
        busy = false
        pendingUndoId = null
        onDone(message)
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
            Text("Share", style = MaterialTheme.typography.titleLarge, fontWeight = FontWeight.SemiBold)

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
            Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                ShareDestination.entries.forEach { destination ->
                    FilterChip(
                        selected = state.destination == destination,
                        onClick = { state.destination = destination },
                        label = { Text(destination.label) },
                        colors = FilterChipDefaults.filterChipColors(
                            selectedContainerColor = colors.accent.subtle,
                            selectedLabelColor = colors.accent.fg
                        )
                    )
                }
            }

            error?.let {
                Text(it, style = MaterialTheme.typography.bodySmall, color = colors.status.danger.fg)
            }

            when (state.destination) {
                ShareDestination.CLIPBOARD -> ClipboardDestination(
                    state = state,
                    captureTicket = captureTicket,
                    existingDescription = existingDescription,
                    busy = busy,
                    onSave = {
                        val itemId = itemIds.firstOrNull() ?: return@ClipboardDestination
                        val ticket = captureTicket ?: return@ClipboardDestination
                        busy = true
                        error = null
                        scope.launch {
                            runCatching {
                                repository.setMetadata(itemId, ticket, state.clipboardDescription)
                                val tags = state.tags()
                                if (tags.isNotEmpty()) repository.tag(itemId, ticket, tags)
                            }.onSuccess { finish("Saved to clipboard") }
                                .onFailure {
                                    busy = false
                                    error = it.message ?: "Save failed"
                                }
                        }
                    }
                )

                ShareDestination.CIRCLE -> CircleDestination(
                    state = state,
                    peers = peers.filter { !it.isSelf },
                    busy = busy,
                    onSend = { targets ->
                        busy = true
                        error = null
                        scope.launch {
                            // NOTE: the workspace.sync wire carries {item_id, device_id} only — the
                            // Circle note has no wire field yet, so it stays a local draft (deviation
                            // from the PRO-86 spec, tracked against a future FFI note param).
                            var sent = 0
                            var failed = 0
                            for (device in targets) {
                                for (itemId in itemIds) {
                                    runCatching { repository.sendToDevice(itemId, device.deviceId) }
                                        .onSuccess { if (it) sent++ else failed++ }
                                        .onFailure { failed++ }
                                }
                            }
                            when {
                                sent > 0 && failed == 0 ->
                                    finish(if (sent == 1) "Sent to 1 device" else "Sent to $sent devices")
                                sent > 0 -> finish("Sent to $sent, failed $failed")
                                else -> {
                                    busy = false
                                    error = "Send failed — devices unreachable"
                                }
                            }
                        }
                    }
                )

                ShareDestination.TEAMS -> TeamsDestination(
                    state = state,
                    rosters = rosters,
                    selfUserId = selfUserId,
                    busy = busy,
                    pendingUndoId = pendingUndoId,
                    onSend = {
                        val validation = ShareSheetLogic.validateTargets(state.teamSelections)
                        if (validation != null) {
                            error = validation
                            return@TeamsDestination
                        }
                        busy = true
                        error = null
                        scope.launch {
                            runCatching {
                                repository.sendMultiTeam(
                                    selections = state.teamSelections,
                                    itemIds = itemIds,
                                    reviewVersions = reviewVersions,
                                    teamMessage = state.teamMessage,
                                    undoDelaySecs = state.undoDelaySecs
                                )
                            }.onSuccess { submission ->
                                when {
                                    submission.isComplete -> finish(ShareSheetLogic.completionSummary(submission))
                                    submission.isCancelled -> finish("Team send cancelled")
                                    submission.undoId != null -> {
                                        pendingUndoId = submission.undoId
                                        scope.launch { pollUntilDone(repository, submission.undoId, ::finish) }
                                    }
                                    else -> {
                                        busy = false
                                        error = "Unexpected response from engine"
                                    }
                                }
                            }.onFailure {
                                busy = false
                                error = it.message ?: "Team send failed"
                            }
                        }
                    },
                    onUndo = { undoId ->
                        scope.launch {
                            runCatching { repository.undoMultiTeam(undoId) }
                                .onSuccess { finish(ShareSheetLogic.completionSummary(it)) }
                                .onFailure {
                                    busy = false
                                    error = it.message ?: "Undo failed"
                                }
                        }
                    }
                )
            }
        }
    }
}

private suspend fun pollUntilDone(
    repository: ShareSheetRepository,
    undoId: String,
    finish: (String) -> Unit
) {
    var polls = 0
    while (polls < 40) {
        delay(400)
        val submission = runCatching { repository.multiTeamResult(undoId) }.getOrNull() ?: return
        if (!submission.isPending) {
            finish(ShareSheetLogic.completionSummary(submission))
            return
        }
        polls++
    }
}

@Composable
private fun ClipboardDestination(
    state: ShareDraftState,
    captureTicket: String?,
    existingDescription: String?,
    busy: Boolean,
    onSave: () -> Unit
) {
    val colors = LocalUniSyncColors.current
    val editable = captureTicket != null
    Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
        OutlinedTextField(
            value = state.tagsText,
            onValueChange = { state.tagsText = it },
            label = { Text("Tags (comma separated)") },
            singleLine = true,
            enabled = editable && !busy,
            modifier = Modifier.fillMaxWidth()
        )
        OutlinedTextField(
            value = if (editable) state.clipboardDescription else existingDescription ?: "",
            onValueChange = { if (editable) state.clipboardDescription = it },
            label = { Text("Description (optional)") },
            minLines = 2,
            enabled = editable && !busy,
            modifier = Modifier.fillMaxWidth()
        )
        if (!editable) {
            Text(
                "Description is captured at share time for new items.",
                style = MaterialTheme.typography.bodySmall,
                color = colors.text.secondary
            )
        }
        if (editable) {
            Button(onClick = onSave, enabled = !busy, modifier = Modifier.fillMaxWidth()) {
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
        OutlinedTextField(
            value = state.circleNote,
            onValueChange = { state.circleNote = it },
            label = { Text("Note (optional)") },
            minLines = 2,
            enabled = !busy,
            modifier = Modifier.fillMaxWidth()
        )
        val selectedPeers = peers.filter { it.deviceId in state.circleDeviceIds }
        Button(
            onClick = { onSend(selectedPeers) },
            enabled = !busy && selectedPeers.isNotEmpty(),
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
private fun TeamsDestination(
    state: ShareDraftState,
    rosters: List<TeamRoster>,
    selfUserId: String?,
    busy: Boolean,
    pendingUndoId: String?,
    onSend: () -> Unit,
    onUndo: (String) -> Unit
) {
    val colors = LocalUniSyncColors.current
    val recipientCount = ShareSheetLogic.recipientCount(state.teamSelections, rosters, selfUserId)

    Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
        if (pendingUndoId != null) {
            LinearProgressIndicator(modifier = Modifier.fillMaxWidth())
            Row(verticalAlignment = Alignment.CenterVertically) {
                Text(
                    "Sending to $recipientCount recipients…",
                    style = MaterialTheme.typography.bodyMedium,
                    modifier = Modifier.weight(1f)
                )
                TextButton(onClick = { onUndo(pendingUndoId) }) { Text("Undo") }
            }
            return@Column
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
                    enabled = !busy,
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

        OutlinedTextField(
            value = state.teamMessage,
            onValueChange = { state.teamMessage = it },
            label = { Text("Message (optional)") },
            minLines = 2,
            enabled = !busy,
            modifier = Modifier.fillMaxWidth()
        )

        Row(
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

        Button(
            onClick = onSend,
            enabled = !busy && recipientCount > 0,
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
    val members = roster.members.filter { it.id != selfUserId }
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
