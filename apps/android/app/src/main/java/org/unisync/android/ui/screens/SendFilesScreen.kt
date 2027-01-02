package org.unisync.android.ui.screens

import android.content.ActivityNotFoundException
import android.icu.lang.UCharacter
import android.icu.lang.UProperty
import android.os.Build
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
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyListScope
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.Checkbox
import androidx.compose.material3.CheckboxDefaults
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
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
import androidx.compose.ui.text.style.TextDirection
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.lifecycle.repeatOnLifecycle
import androidx.lifecycle.viewmodel.compose.viewModel
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.json.JSONObject
import org.unisync.android.clipboard.SendStageManager
import org.unisync.android.clipboard.receivedFilesDirectory
import org.unisync.android.clipboard.toggleRecipient
import org.unisync.android.nativebridge.EngineStatus
import org.unisync.android.nativebridge.FileTransfer
import org.unisync.android.nativebridge.UniSyncBridge
import org.unisync.android.ui.components.LocalDockInset
import org.unisync.android.ui.components.ConfirmDialog
import org.unisync.android.ui.components.PeerAvatarCircle
import org.unisync.android.ui.components.SettingsGroup
import org.unisync.android.ui.components.SwitchRow
import org.unisync.android.ui.components.TransportBadge
import org.unisync.android.ui.components.UniSyncCard
import org.unisync.android.ui.components.UniSyncIcons
import org.unisync.android.ui.components.UniSyncPill
import org.unisync.android.ui.components.announced
import org.unisync.android.ui.components.peerPlatformIcon
import org.unisync.android.ui.components.uniSyncFieldColors
import org.unisync.android.ui.state.ClipActions
import org.unisync.android.ui.state.FileAction
import org.unisync.android.ui.state.SendFilesModel
import org.unisync.android.ui.state.formatBytes
import org.unisync.android.ui.state.platformLabel
import org.unisync.android.ui.state.tier
import org.unisync.android.ui.theme.UniSyncCaption
import org.unisync.android.ui.theme.UniSyncPrefsState
import org.unisync.android.ui.theme.UniSyncSpacing
import org.unisync.android.ui.theme.UniSyncTheme
import java.io.File

/** Stopping a transfer can't be resumed, so ask first once this much has moved. */
private const val CONFIRM_CANCEL_BYTES = 50L * 1024 * 1024

internal fun parseTransferActionOutcome(
    response: JSONObject?,
    successMessage: String,
    failureFallback: String
): Pair<Boolean, String> {
    if (response?.optBoolean("ok", false) == true) return true to successMessage
    val err = response?.optString("error")?.takeIf { it.isNotBlank() && it != "null" }
    return false to (err ?: failureFallback)
}

/** Direct, unlimited-size E2EE file transfer screen (LocalSend / SendAnywhere style). */
@OptIn(ExperimentalLayoutApi::class)
@Composable
fun SendFilesScreen(
    prefs: UniSyncPrefsState,
    status: EngineStatus?,
    actions: ClipActions,
    modifier: Modifier = Modifier,
    onPairDevice: () -> Unit = {},
    listState: LazyListState = rememberLazyListState(),
    openHistory: Boolean = false,
    onHistoryOpened: () -> Unit = {}
) {
    val c = UniSyncTheme.colors
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    val recipients = remember(status) {
        status?.peers.orEmpty().filterNot { it.isSelf }.distinctBy { it.deviceId }
    }
    val recipientIds = recipients.map { it.deviceId }
    var chosenIds by rememberSaveable { mutableStateOf(emptyList<String>()) }
    val selectedIds = chosenIds.filter { it in recipientIds }
    LaunchedEffect(status != null, recipientIds) {
        if (status != null) chosenIds = chosenIds.filter { it in recipientIds }
    }
    var pickerIds by rememberSaveable { mutableStateOf(emptyList<String>()) }
    var transfers by remember { mutableStateOf<List<FileTransfer>>(emptyList()) }
    var transferListLoaded by remember { mutableStateOf(false) }
    var pendingTransferIds by remember { mutableStateOf<Set<String>>(emptySet()) }
    var note by rememberSaveable { mutableStateOf("") }
    val model = viewModel<SendFilesModel>()
    val busy = model.sending || pickerIds.isNotEmpty() || model.feedback != null
    val stateVersion by UniSyncBridge.stateVersion.collectAsStateWithLifecycle()

    val downloadDir = remember(context) { receivedFilesDirectory(context).absolutePath }

    fun runTransferAction(
        transferId: String,
        successMessage: String,
        failureFallback: String,
        call: () -> JSONObject
    ) {
        if (transferId in pendingTransferIds) return
        pendingTransferIds = pendingTransferIds + transferId
        scope.launch {
            try {
                val response = withContext(Dispatchers.IO) { runCatching(call).getOrNull() }
                val (ok, message) = parseTransferActionOutcome(response, successMessage, failureFallback)
                withContext(Dispatchers.IO) { SendStageManager.refreshTransfers(context) }?.let { transfers = it }
                if (ok) actions.confirmFeedback() else actions.rejectFeedback()
                actions.message(message)
            } finally {
                pendingTransferIds = pendingTransferIds - transferId
            }
        }
    }

    fun cancelTransfer(transferId: String) = runTransferAction(
        transferId = transferId,
        successMessage = "Transfer cancelled",
        failureFallback = "Couldn't cancel transfer"
    ) { UniSyncBridge.cancelTransfer(transferId, "Cancelled") }

    var confirmCancelId by rememberSaveable { mutableStateOf<String?>(null) }
    transfers.firstOrNull { it.transferId == confirmCancelId && it.status == "transferring" }?.let { running ->
        ConfirmDialog(
            title = "Stop this transfer?",
            text = "${formatBytes(running.transferredBytes)} of ${formatBytes(running.totalBytes)} has moved. " +
                "It can’t be resumed later.",
            confirmLabel = "Stop transfer",
            dismissLabel = "Keep going",
            onConfirm = { cancelTransfer(running.transferId) },
            onDismiss = { confirmCancelId = null }
        )
    }

    // Every other change arrives through stateVersion, so only a running transfer needs polling.
    val lifecycle = LocalLifecycleOwner.current.lifecycle
    LaunchedEffect(model.sending, stateVersion, lifecycle) {
        lifecycle.repeatOnLifecycle(Lifecycle.State.STARTED) {
            do {
                withContext(Dispatchers.IO) {
                    SendStageManager.refreshTransfers(context)
                }?.let {
                    transfers = it
                    transferListLoaded = true
                }
                delay(400L)
            } while (transfers.any { it.status == "transferring" })
        }
    }

    val filePicker = rememberLauncherForActivityResult(
        contract = ActivityResultContracts.OpenMultipleDocuments()
    ) { uris ->
        // The selection belongs to this picker launch, even if Circle changes while it is open.
        val targets = pickerIds
        pickerIds = emptyList()
        model.send(context, uris, targets, note)
    }

    LaunchedEffect(model.autoAcceptResult, prefs) {
        val result = model.autoAcceptResult ?: return@LaunchedEffect
        prefs.refreshAutoAcceptTransfers()
        result.error?.let {
            actions.rejectFeedback()
            actions.message(it)
        }
        model.acknowledgeAutoAcceptResult()
    }

    LaunchedEffect(model.feedback) {
        val feedback = model.feedback ?: return@LaunchedEffect
        feedback.retryIds?.let { ids ->
            chosenIds = if (status == null) ids else ids.filter { it in recipientIds }
            if (chosenIds.isEmpty()) note = ""
        }
        if (feedback.started) actions.confirmFeedback() else actions.rejectFeedback()
        actions.message(feedback.message)
        model.acknowledge()
    }

    fun LazyListScope.transferGroup(title: String, group: List<FileTransfer>) {
        if (group.isEmpty()) return
        item(key = title) {
            Text(
                title,
                style = MaterialTheme.typography.titleSmall,
                color = c.text.secondary,
                modifier = Modifier.padding(horizontal = 4.dp)
            )
        }
        items(group, key = { it.transferId }) { t ->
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
                    UniSyncPill(t.statusLabel(), uppercase = false)
                }
                Text(
                    text = "${t.totalFiles} file(s) · ${formatBytes(t.transferredBytes)} / ${formatBytes(t.totalBytes)}" +
                        if (t.status == "transferring" && t.bytesPerSec > 0L) " · ${formatBytes(t.bytesPerSec)}/s" else "",
                    style = MaterialTheme.typography.bodySmall,
                    color = c.text.secondary,
                    modifier = Modifier.padding(top = 4.dp)
                )
                for (part in remember(t.direction, t.note) { t.incomingNoteParts() }) {
                    Text(
                        text = part,
                        style = MaterialTheme.typography.bodyMedium.copy(textDirection = TextDirection.Content),
                        color = c.text.secondary,
                        modifier = Modifier.fillMaxWidth().padding(top = 6.dp)
                            .heightIn(max = 96.dp)
                            .verticalScroll(rememberScrollState())
                            .semantics { contentDescription = "Note: $part" }
                    )
                }
                if (t.status == "completed" && t.direction == "incoming") {
                    t.savedPaths.forEach { path ->
                        Text(
                            File(path).name,
                            style = MaterialTheme.typography.titleSmall,
                            modifier = Modifier.padding(top = 8.dp)
                        )
                        FlowRow(horizontalArrangement = Arrangement.spacedBy(4.dp)) {
                            TextButton(
                                onClick = { actions.transferFile(t.transferId, path, FileAction.OPEN) },
                                modifier = Modifier.heightIn(min = 48.dp)
                            ) { Text("Open") }
                            TextButton(
                                onClick = { actions.transferFile(t.transferId, path, FileAction.SAVE) },
                                modifier = Modifier.heightIn(min = 48.dp)
                            ) { Text("Save as") }
                            TextButton(
                                onClick = { actions.transferFile(t.transferId, path, FileAction.SHARE) },
                                modifier = Modifier.heightIn(min = 48.dp)
                            ) { Text("Share") }
                            TextButton(
                                onClick = { actions.transferFile(t.transferId, path, FileAction.COPY) },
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
                val transferBusy = t.transferId in pendingTransferIds
                Row(
                    modifier = Modifier.padding(top = 8.dp),
                    horizontalArrangement = Arrangement.spacedBy(8.dp)
                ) {
                    if (t.isIncomingOffer()) {
                        Button(
                            enabled = !transferBusy,
                            onClick = {
                                runTransferAction(
                                    transferId = t.transferId,
                                    successMessage = "Transfer accepted",
                                    failureFallback = "Couldn't accept transfer"
                                ) { UniSyncBridge.acceptTransfer(t.transferId, downloadDir) }
                            },
                            colors = ButtonDefaults.buttonColors(
                                containerColor = c.accent.solid,
                                contentColor = c.accent.onSolid
                            ),
                            modifier = Modifier.heightIn(min = 48.dp)
                        ) { Text("Accept") }
                        TextButton(
                            enabled = !transferBusy,
                            onClick = {
                                runTransferAction(
                                    transferId = t.transferId,
                                    successMessage = "Transfer declined",
                                    failureFallback = "Couldn't decline transfer"
                                ) { UniSyncBridge.declineTransfer(t.transferId, "Declined") }
                            },
                            modifier = Modifier.heightIn(min = 48.dp)
                        ) { Text("Decline", color = c.status.danger.fg) }
                    }
                    if (t.status == "transferring" || (t.direction == "outgoing" && (t.status == "offered" || t.needsSources))) {
                        TextButton(
                            enabled = !transferBusy,
                            onClick = {
                                val ask = t.status == "transferring" && t.transferredBytes > CONFIRM_CANCEL_BYTES
                                if (ask) confirmCancelId = t.transferId else cancelTransfer(t.transferId)
                            },
                            modifier = Modifier.heightIn(min = 48.dp)
                        ) { Text("Cancel", color = c.status.danger.fg) }
                    }
                }
            }
        }
    }

    val (incomingOffers, otherTransfers) = transfers.partition { it.isIncomingOffer() }
    LaunchedEffect(openHistory, transferListLoaded, incomingOffers.size) {
        if (openHistory && transferListLoaded) {
            listState.scrollToItem(transferHistoryIndex(incomingOffers.size))
            onHistoryOpened()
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
            bottom = LocalDockInset.current + 20.dp
        ),
        verticalArrangement = Arrangement.spacedBy(UniSyncSpacing.sectionGap)
    ) {
        transferGroup("Incoming offers", incomingOffers)
        item {
            SettingsGroup("File transfers", UniSyncIcons.Transfers) {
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
                            "Pair another device to send and receive files.",
                            style = MaterialTheme.typography.bodyMedium,
                            color = c.text.secondary
                        )
                        Button(onClick = onPairDevice, modifier = Modifier.heightIn(min = 48.dp)) {
                            Text("Pair a device")
                        }
                    } else {
                        Row(
                            modifier = Modifier.fillMaxWidth(),
                            verticalAlignment = Alignment.CenterVertically
                        ) {
                            Text(
                                "Recipients · ${selectedIds.size} selected",
                                modifier = Modifier.weight(1f),
                                style = MaterialTheme.typography.labelLarge,
                                color = c.text.primary
                            )
                            if (recipients.size > 1) {
                                val allSelected = selectedIds.size == recipients.size
                                TextButton(
                                    enabled = !busy,
                                    onClick = { chosenIds = if (allSelected) emptyList() else recipientIds }
                                ) { Text(if (allSelected) "Clear all" else "Select all") }
                            }
                        }
                        for (peer in recipients) key(peer.deviceId) {
                            val selected = peer.deviceId in selectedIds
                            val state = when {
                                peer.connected -> "Online"
                                peer.seenOnLan -> "Nearby"
                                else -> "Offline"
                            }
                            val shape = RoundedCornerShape(12.dp)
                            val surface = if (selected) c.surface.recess else c.surface.raised
                            Row(
                                modifier = Modifier
                                    .fillMaxWidth()
                                    .clip(shape)
                                    .background(surface)
                                    .border(1.dp, if (selected) c.accent.border else c.border.subtle, shape)
                                    .toggleable(value = selected, enabled = !busy, role = Role.Checkbox) {
                                        chosenIds = chosenIds.toggleRecipient(peer.deviceId)
                                    }
                                    .padding(horizontal = 12.dp, vertical = 10.dp),
                                verticalAlignment = Alignment.CenterVertically,
                                horizontalArrangement = Arrangement.spacedBy(10.dp)
                            ) {
                                PeerAvatarCircle(
                                    icon = peerPlatformIcon(peer.platform),
                                    selected = selected,
                                    online = peer.connected,
                                    nearby = peer.seenOnLan,
                                    showDot = true,
                                    avatarSize = 36.dp,
                                    dotSize = 7.dp,
                                    cutoutColor = surface
                                )
                                Column(Modifier.weight(1f)) {
                                    Text(
                                        text = peer.deviceName,
                                        style = MaterialTheme.typography.labelLarge,
                                        color = if (selected) c.accent.fg else c.text.primary,
                                        maxLines = 2,
                                        overflow = TextOverflow.Ellipsis
                                    )
                                    Text(
                                        text = "${platformLabel(peer.platform)} · $state",
                                        style = UniSyncCaption,
                                        color = c.text.tertiary
                                    )
                                }
                                if (peer.connected) TransportBadge(peer.tier())
                                Checkbox(checked = selected, onCheckedChange = null, enabled = !busy, colors = CheckboxDefaults.colors(uncheckedColor = UniSyncTheme.colors.border.control))
                            }
                        }
                        if (recipients.any { it.deviceId in selectedIds && !it.connected }) {
                            Text(
                                "UniSync will try to reconnect to the offline devices you selected.",
                                style = MaterialTheme.typography.bodySmall,
                                color = c.text.tertiary
                            )
                        }
                        OutlinedTextField(
                            enabled = !busy,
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
                                if (!model.sending && pickerIds.isEmpty() && selectedIds.isNotEmpty()) {
                                    pickerIds = selectedIds
                                    try {
                                        filePicker.launch(arrayOf("*/*"))
                                    } catch (_: ActivityNotFoundException) {
                                        pickerIds = emptyList()
                                        actions.message("No file picker is available.")
                                    }
                                }
                            },
                            enabled = !busy && selectedIds.isNotEmpty(),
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
                                    model.sending -> "Preparing transfers…"
                                    selectedIds.isEmpty() -> "Select a device to send files"
                                    selectedIds.size == 1 -> "Choose files for 1 device"
                                    else -> "Choose files for ${selectedIds.size} devices"
                                }
                            )
                        }
                    }
                }
            }
        }

        item {
            SettingsGroup("Receiving", UniSyncIcons.TypeFolder) {
                SwitchRow(
                    title = "Automatically accept files from my devices",
                    subtitle = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
                        "Received files go to Downloads/UniSync."
                    } else {
                        "Receives files into UniSync. Use Save as to choose where to keep a copy."
                    },
                    checked = prefs.autoAcceptTransfers,
                    enabled = !model.configuringTransfers && model.autoAcceptResult == null,
                    onCheckedChange = { enabled -> model.setAutoAccept(context, enabled, downloadDir) }
                )
            }
        }

        if (otherTransfers.isEmpty()) {
            item(key = "empty-transfer-history") {
                Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                    Text("Active and recent transfers", style = MaterialTheme.typography.titleSmall)
                    Text("No active or recent transfers.", color = c.text.secondary)
                }
            }
        } else {
            transferGroup("Active and recent transfers", otherTransfers)
        }

    }
}


// Incoming offers have a heading when present, followed by the Send and Receiving sections.
internal fun transferHistoryIndex(incomingOffers: Int): Int =
    2 + if (incomingOffers == 0) 0 else incomingOffers + 1

internal fun FileTransfer.isIncomingOffer(): Boolean = direction == "incoming" && status == "offered"

internal fun FileTransfer.statusLabel(): String = when (status) {
    "offered" -> if (isIncomingOffer()) "Ready to accept" else "Waiting for acceptance"
    "transferring" -> if (direction == "incoming") "Receiving" else "Sending"
    "completed" -> if (direction == "incoming") "Received" else "Sent"
    "declined" -> "Declined"
    "cancelled" -> "Cancelled"
    "failed" -> "Failed"
    else -> "Status unavailable"
}

// Keep line breaks, the Arabic end-of-ayah mark, joiners and emoji tag sequences.
private val noteControls = Regex("""[\p{Cc}\p{Cf}&&[^\n\u06DD\u200C\u200D\x{E0020}-\x{E007F}]]""")

private fun isVisibleNoteCodePoint(point: Int): Boolean =
    !UCharacter.isUWhiteSpace(point) && !UCharacter.hasBinaryProperty(point, UProperty.DEFAULT_IGNORABLE_CODE_POINT) &&
        java.lang.Character.getType(point) != java.lang.Character.NON_SPACING_MARK.toInt() &&
        java.lang.Character.getType(point) != java.lang.Character.ENCLOSING_MARK.toInt()

internal fun FileTransfer.incomingNoteParts(): List<String> {
    if (direction != "incoming" || note == null) return emptyList()
    var body = note.replace("\r\n", "\n").replace('\r', '\n').replace('\t', ' ').replace(noteControls, "")
    val parts = mutableListOf<String>()
    // Give each trailing engine notice its own bounded area, even after a very long sender note.
    for (prefix in listOf("Created separate folders: ", "Renamed paths include: ")) {
        val last = body.substringAfterLast('\n')
        if (last.startsWith(prefix)) {
            parts.add(0, last)
            body = body.substringBeforeLast('\n', "")
        }
    }
    if (body.codePoints().anyMatch(::isVisibleNoteCodePoint)) parts.add(0, body)
    return parts
}
