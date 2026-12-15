package org.unisync.android.ui.screens

import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.unisync.android.clipboard.SendStageManager
import org.unisync.android.clipboard.receivedFilesDirectory
import org.unisync.android.nativebridge.EngineStatus
import org.unisync.android.nativebridge.FileTransfer
import org.unisync.android.nativebridge.UniSyncBridge
import org.unisync.android.ui.components.PeerAvatarCircle
import org.unisync.android.ui.components.SettingRow
import org.unisync.android.ui.components.SettingsGroup
import org.unisync.android.ui.components.TransportBadge
import org.unisync.android.ui.components.UniSyncCard
import org.unisync.android.ui.components.UniSyncIcons
import org.unisync.android.ui.components.UniSyncPill
import org.unisync.android.ui.components.UniSyncSwitch
import org.unisync.android.ui.components.peerPlatformIcon
import org.unisync.android.ui.components.uniSyncFieldColors
import org.unisync.android.ui.state.ClipActions
import org.unisync.android.ui.state.FileAction
import org.unisync.android.ui.state.formatBytes
import org.unisync.android.ui.state.platformLabel
import org.unisync.android.ui.state.tier
import org.unisync.android.ui.theme.UniSyncCaption
import org.unisync.android.ui.theme.UniSyncPrefsState
import org.unisync.android.ui.theme.UniSyncSpacing
import org.unisync.android.ui.theme.UniSyncTheme
import java.io.File

/** Direct, unlimited-size E2EE file transfer screen (LocalSend / SendAnywhere style). */
@OptIn(ExperimentalLayoutApi::class)
@Composable
fun SendFilesScreen(
    prefs: UniSyncPrefsState,
    status: EngineStatus?,
    actions: ClipActions,
    modifier: Modifier = Modifier,
    listState: LazyListState = rememberLazyListState()
) {
    val c = UniSyncTheme.colors
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    val recipients = remember(status) {
        status?.peers?.filter { !it.isSelf }.orEmpty()
    }
    var chosenPeerId by rememberSaveable { mutableStateOf<String?>(null) }
    val selectedPeerId = recipients.firstOrNull { it.deviceId == chosenPeerId }?.deviceId
        ?: recipients.firstOrNull { it.connected }?.deviceId
        ?: recipients.firstOrNull()?.deviceId
    var pickerPeerId by rememberSaveable { mutableStateOf<String?>(null) }
    var transfers by remember { mutableStateOf<List<FileTransfer>>(emptyList()) }
    val stateVersion by UniSyncBridge.stateVersion.collectAsState()
    var note by rememberSaveable { mutableStateOf("") }
    var sending by remember { mutableStateOf(false) }

    val downloadDir = remember(context) { receivedFilesDirectory(context).absolutePath }

    LaunchedEffect(stateVersion) {
        transfers = withContext(Dispatchers.IO) {
            val list = runCatching { UniSyncBridge.listTransfers() }.getOrDefault(emptyList())
            SendStageManager.cleanupCompletedTransfers(context, list)
            list
        }
    }

    LaunchedEffect(Unit) {
        while (true) {
            transfers = withContext(Dispatchers.IO) {
                val list = runCatching { UniSyncBridge.listTransfers() }.getOrDefault(emptyList())
                SendStageManager.cleanupCompletedTransfers(context, list)
                list
            }
            val active = transfers.any { it.status == "transferring" || it.status == "offered" }
            delay(if (active) 400L else 1_800L)
        }
    }

    val filePicker = rememberLauncherForActivityResult(
        contract = ActivityResultContracts.OpenMultipleDocuments()
    ) { uris ->
        val peerId = pickerPeerId
        pickerPeerId = null
        if (uris.isEmpty() || peerId == null) return@rememberLauncherForActivityResult
        sending = true
        scope.launch(Dispatchers.IO) {
            val stage = runCatching { SendStageManager.stageUris(context, uris) }.getOrNull()
            if (stage == null || stage.stagedPaths.isEmpty()) {
                withContext(Dispatchers.Main) {
                    sending = false
                    actions.rejectFeedback()
                    actions.message("Couldn't read the selected file(s). Try picking them again.")
                }
                return@launch
            }
            val resp = runCatching {
                UniSyncBridge.sendFiles(peerId, stage.stagedPaths, note.trim().ifBlank { null })
            }.getOrNull()
            val ok = resp?.optBoolean("ok", false) == true
            val transferId = if (ok) {
                resp?.optJSONObject("data")?.optString("transfer_id")?.takeIf { it.isNotBlank() && it != "null" }
            } else {
                null
            }
            SendStageManager.bindOrDiscard(stage.stageDir, if (ok) (transferId ?: "pending-${stage.stageDir.name}") else null)
            withContext(Dispatchers.Main) {
                sending = false
                if (ok) {
                    note = ""
                    actions.confirmFeedback()
                    actions.message(
                        if (stage.failedCount > 0) {
                            "Streaming ${stage.stagedPaths.size} file(s) (${stage.failedCount} couldn't be read)"
                        } else {
                            "Streaming ${stage.stagedPaths.size} file(s)…"
                        }
                    )
                } else {
                    actions.rejectFeedback()
                    actions.message(
                        resp?.optString("error")?.takeIf { it.isNotBlank() && it != "null" } ?: "Send failed"
                    )
                }
            }
        }
    }

    LazyColumn(
        state = listState,
        modifier = modifier
            .fillMaxSize()
            .imePadding(),
        contentPadding = PaddingValues(
            start = UniSyncSpacing.screen,
            end = UniSyncSpacing.screen,
            top = 8.dp,
            bottom = 32.dp
        ),
        verticalArrangement = Arrangement.spacedBy(UniSyncSpacing.sectionGap)
    ) {
        item {
            SettingsGroup("File Transfers", UniSyncIcons.Transfers) {
                Column(
                    modifier = Modifier.padding(vertical = 8.dp),
                    verticalArrangement = Arrangement.spacedBy(10.dp)
                ) {
                    Text(
                        "Send and receive files of any size directly with your paired devices — encrypted end to end.",
                        style = MaterialTheme.typography.bodySmall,
                        color = c.text.secondary
                    )
                    if (recipients.isEmpty()) {
                        Text(
                            "No other devices are paired. Pair one in Circle to send or receive files.",
                            style = MaterialTheme.typography.bodyMedium,
                            color = c.text.tertiary
                        )
                    } else {
                        val selectedPeer = recipients.firstOrNull { it.deviceId == selectedPeerId }
                        Text("Recipient", style = MaterialTheme.typography.labelLarge, color = c.text.primary)
                        LazyRow(
                            modifier = Modifier
                                .fillMaxWidth()
                                .selectableGroup(),
                            horizontalArrangement = Arrangement.spacedBy(12.dp)
                        ) {
                            items(recipients, key = { it.deviceId }) { peer ->
                                val selected = peer.deviceId == selectedPeerId
                                val state = when {
                                    peer.connected -> "Online"
                                    peer.seenOnLan -> "Nearby"
                                    else -> "Offline"
                                }
                                Column(
                                    modifier = Modifier
                                        .widthIn(min = 68.dp, max = 88.dp)
                                        .clip(RoundedCornerShape(14.dp))
                                        .background(if (selected) c.surface.recess else c.surface.raised)
                                        .border(
                                            1.dp,
                                            if (selected) c.accent.border else c.border.subtle,
                                            RoundedCornerShape(14.dp)
                                        )
                                        .selectable(selected = selected, role = Role.RadioButton) {
                                            chosenPeerId = peer.deviceId
                                        }
                                        .padding(horizontal = 8.dp, vertical = 10.dp)
                                        .semantics {
                                            contentDescription = "${peer.deviceName}, $state" + if (selected) ", selected" else ""
                                        },
                                    horizontalAlignment = Alignment.CenterHorizontally,
                                    verticalArrangement = Arrangement.spacedBy(6.dp)
                                ) {
                                    PeerAvatarCircle(
                                        icon = peerPlatformIcon(peer.platform),
                                        selected = selected,
                                        online = peer.connected,
                                        nearby = peer.seenOnLan,
                                        showDot = true,
                                        avatarSize = 48.dp,
                                        dotSize = 7.dp,
                                        cutoutColor = if (selected) c.surface.recess else c.surface.raised
                                    )
                                    Text(
                                        text = peer.deviceName,
                                        style = MaterialTheme.typography.labelMedium,
                                        color = if (selected) c.accent.fg else c.text.primary,
                                        maxLines = 1,
                                        overflow = TextOverflow.Ellipsis,
                                        textAlign = TextAlign.Center
                                    )
                                    Text(
                                        text = state,
                                        style = UniSyncCaption,
                                        color = if (peer.connected) c.status.success.fg else c.text.tertiary,
                                        maxLines = 1
                                    )
                                }
                            }
                        }
                        selectedPeer?.let { peer ->
                            Row(
                                modifier = Modifier
                                    .fillMaxWidth()
                                    .clip(RoundedCornerShape(10.dp))
                                    .background(c.surface.recess)
                                    .border(1.dp, c.border.subtle, RoundedCornerShape(10.dp))
                                    .padding(horizontal = 12.dp, vertical = 8.dp),
                                verticalAlignment = Alignment.CenterVertically,
                                horizontalArrangement = Arrangement.SpaceBetween
                            ) {
                                Column(Modifier.weight(1f)) {
                                    Text(
                                        text = peer.deviceName,
                                        style = MaterialTheme.typography.labelLarge,
                                        color = c.text.primary,
                                        maxLines = 1,
                                        overflow = TextOverflow.Ellipsis
                                    )
                                    Text(
                                        text = platformLabel(peer.platform),
                                        style = UniSyncCaption,
                                        color = c.text.tertiary
                                    )
                                }
                                TransportBadge(peer.tier())
                            }
                        }
                        if (recipients.any { !it.connected }) {
                            Text(
                                "Sending to an offline device reconnects automatically when it’s reachable.",
                                style = MaterialTheme.typography.bodySmall,
                                color = c.text.tertiary
                            )
                        }
                        OutlinedTextField(
                            value = note,
                            onValueChange = { note = it },
                            label = { Text("Optional note") },
                            singleLine = true,
                            shape = RoundedCornerShape(8.dp),
                            colors = uniSyncFieldColors(),
                            modifier = Modifier.fillMaxWidth()
                        )
                        Button(
                            onClick = {
                                pickerPeerId = selectedPeerId
                                filePicker.launch(arrayOf("*/*"))
                            },
                            enabled = !sending && selectedPeerId != null,
                            colors = ButtonDefaults.buttonColors(
                                containerColor = c.accent.solid,
                                contentColor = c.accent.onSolid
                            ),
                            modifier = Modifier
                                .fillMaxWidth()
                                .heightIn(min = 48.dp)
                        ) {
                            Text(
                                when {
                                    sending -> "Preparing stream…"
                                    recipients.any { it.deviceId == selectedPeerId && !it.connected } ->
                                        "Reconnect and send"
                                    else -> "Choose files to send (any size)"
                                }
                            )
                        }
                    }
                }
            }
        }

        item {
            SettingsGroup("Receiving", UniSyncIcons.TypeFolder) {
                SettingRow(
                    title = "Auto-accept from trusted Circle",
                    subtitle = "Receives files into UniSync. Use Save as to choose where to keep a copy.",
                    trailing = {
                        UniSyncSwitch(
                            checked = prefs.autoAcceptTransfers,
                            onCheckedChange = { enabled ->
                                prefs.updateAutoAcceptTransfers(enabled)
                                scope.launch(Dispatchers.IO) {
                                    runCatching { UniSyncBridge.configureTransfers(enabled, downloadDir) }
                                }
                            }
                        )
                    }
                )
            }
        }

        if (transfers.isNotEmpty()) {
            item {
                Text(
                    "Active & recent transfers (${transfers.size})",
                    style = MaterialTheme.typography.titleSmall,
                    color = c.text.secondary,
                    modifier = Modifier.padding(horizontal = 4.dp)
                )
            }
            items(transfers, key = { it.transferId }) { t ->
                val progress = if (t.totalBytes > 0L) {
                    (t.transferredBytes.toFloat() / t.totalBytes.toFloat()).coerceIn(0f, 1f)
                } else if (t.status == "completed") 1f else 0f

                UniSyncCard(modifier = Modifier.fillMaxWidth()) {
                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        horizontalArrangement = Arrangement.SpaceBetween,
                        verticalAlignment = Alignment.CenterVertically
                    ) {
                        Text(
                            text = "${if (t.direction == "outgoing") "To" else "From"} ${t.peerDeviceName}",
                            style = MaterialTheme.typography.titleSmall,
                            color = c.text.primary,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                            modifier = Modifier.weight(1f)
                        )
                        UniSyncPill(t.status, uppercase = false)
                    }
                    Text(
                        text = "${t.totalFiles} file(s) · ${formatBytes(t.transferredBytes)} / ${formatBytes(t.totalBytes)}" +
                            if (t.status == "transferring" && t.bytesPerSec > 0L) " · ${formatBytes(t.bytesPerSec)}/s" else "",
                        style = MaterialTheme.typography.bodySmall,
                        color = c.text.secondary,
                        modifier = Modifier.padding(top = 4.dp)
                    )
                    if (t.status == "completed" && t.direction == "incoming") {
                        t.savedPaths.forEach { path ->
                            Text(
                                File(path).name,
                                style = MaterialTheme.typography.titleSmall,
                                modifier = Modifier.padding(top = 8.dp)
                            )
                            FlowRow(horizontalArrangement = Arrangement.spacedBy(4.dp)) {
                                TextButton(
                                    onClick = { actions.transferFile(path, FileAction.OPEN) },
                                    modifier = Modifier.heightIn(min = 48.dp)
                                ) { Text("Open") }
                                TextButton(
                                    onClick = { actions.transferFile(path, FileAction.SAVE) },
                                    modifier = Modifier.heightIn(min = 48.dp)
                                ) { Text("Save as") }
                                TextButton(
                                    onClick = { actions.transferFile(path, FileAction.SHARE) },
                                    modifier = Modifier.heightIn(min = 48.dp)
                                ) { Text("Share") }
                                TextButton(
                                    onClick = { actions.transferFile(path, FileAction.COPY) },
                                    modifier = Modifier.heightIn(min = 48.dp)
                                ) { Text("Copy") }
                            }
                        }
                    } else if (!t.currentFile.isNullOrBlank()) {
                        Text(
                            text = t.currentFile,
                            style = MaterialTheme.typography.bodySmall,
                            color = c.text.tertiary,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis
                        )
                    }
                    if (t.status == "transferring" || t.status == "completed") {
                        Spacer(Modifier.height(8.dp))
                        LinearProgressIndicator(
                            progress = { progress },
                            color = c.accent.solid,
                            modifier = Modifier.fillMaxWidth()
                        )
                    }
                    if (!t.error.isNullOrBlank()) {
                        Text(
                            text = t.error,
                            style = MaterialTheme.typography.bodySmall,
                            color = c.status.danger.fg,
                            modifier = Modifier.padding(top = 6.dp)
                        )
                    }
                    Row(
                        modifier = Modifier.padding(top = 8.dp),
                        horizontalArrangement = Arrangement.spacedBy(8.dp)
                    ) {
                        if (t.direction == "incoming" && t.status == "offered") {
                            Button(
                                onClick = {
                                    scope.launch(Dispatchers.IO) {
                                        runCatching { UniSyncBridge.acceptTransfer(t.transferId, downloadDir) }
                                    }
                                },
                                colors = ButtonDefaults.buttonColors(
                                    containerColor = c.accent.solid,
                                    contentColor = c.accent.onSolid
                                ),
                                modifier = Modifier.heightIn(min = 48.dp)
                            ) { Text("Accept") }
                            TextButton(
                                onClick = {
                                    scope.launch(Dispatchers.IO) {
                                        runCatching { UniSyncBridge.declineTransfer(t.transferId, "Declined") }
                                    }
                                },
                                modifier = Modifier.heightIn(min = 48.dp)
                            ) { Text("Decline", color = c.status.danger.fg) }
                        }
                        if (t.status == "transferring" || (t.direction == "outgoing" && t.status == "offered")) {
                            TextButton(
                                onClick = {
                                    scope.launch(Dispatchers.IO) {
                                        runCatching { UniSyncBridge.cancelTransfer(t.transferId, "Cancelled") }
                                    }
                                },
                                modifier = Modifier.heightIn(min = 48.dp)
                            ) { Text("Cancel", color = c.status.danger.fg) }
                        }
                    }
                }
            }
        }
    }
}
