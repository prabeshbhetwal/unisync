package org.unisync.android.ui.screens

import android.content.Context
import android.net.Uri
import android.provider.OpenableColumns
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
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
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.unisync.android.clipboard.receivedFilesDirectory
import org.unisync.android.nativebridge.EngineStatus
import org.unisync.android.nativebridge.FileTransfer
import org.unisync.android.nativebridge.UniSyncBridge
import org.unisync.android.ui.components.SettingRow
import org.unisync.android.ui.components.SettingsGroup
import org.unisync.android.ui.components.UniSyncCard
import org.unisync.android.ui.components.UniSyncIcons
import org.unisync.android.ui.components.UniSyncPill
import org.unisync.android.ui.components.UniSyncSwitch
import org.unisync.android.ui.components.uniSyncFieldColors
import org.unisync.android.ui.state.ClipActions
import org.unisync.android.ui.state.FileAction
import org.unisync.android.ui.state.formatBytes
import org.unisync.android.ui.theme.UniSyncSpacing
import org.unisync.android.ui.theme.UniSyncTheme
import java.io.File

private fun resolveUriFileName(context: Context, uri: Uri): String {
    runCatching {
        context.contentResolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME), null, null, null)?.use { c ->
            if (c.moveToFirst()) {
                val idx = c.getColumnIndex(OpenableColumns.DISPLAY_NAME)
                if (idx >= 0) {
                    val name = c.getString(idx)
                    if (!name.isNullOrBlank()) {
                        return name.replace('/', '_').replace('\\', '_')
                    }
                }
            }
        }
    }
    return "unisync-${System.currentTimeMillis()}.bin"
}

/** Direct, unlimited-size E2EE file transfer screen (LocalSend / SendAnywhere style). */
@OptIn(ExperimentalLayoutApi::class)
@Composable
fun SendFilesScreen(
    status: EngineStatus?,
    actions: ClipActions,
    modifier: Modifier = Modifier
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
    var note by rememberSaveable { mutableStateOf("") }
    var autoAccept by remember { mutableStateOf(true) }
    var sending by remember { mutableStateOf(false) }

    val downloadDir = remember(context) { receivedFilesDirectory(context).absolutePath }

    LaunchedEffect(Unit) {
        while (true) {
            transfers = withContext(Dispatchers.IO) {
                runCatching { UniSyncBridge.listTransfers() }.getOrDefault(emptyList())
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
            val staged = mutableListOf<String>()
            val stageDir = File(context.cacheDir, "send-stage").apply { mkdirs() }
            for (uri in uris) {
                runCatching {
                    val out = File(stageDir, resolveUriFileName(context, uri))
                    context.contentResolver.openInputStream(uri)?.use { input ->
                        out.outputStream().use { output ->
                            input.copyTo(output, bufferSize = 256 * 1024)
                        }
                    }
                    if (out.exists()) staged.add(out.absolutePath)
                }
            }
            if (staged.isNotEmpty()) {
                val resp = runCatching {
                    UniSyncBridge.sendFiles(peerId, staged, note.trim().ifBlank { null })
                }.getOrNull()
                val ok = resp?.optBoolean("ok", false) == true
                actions.message(
                    if (ok) "Streaming ${staged.size} file(s)…"
                    else resp?.optString("error", "Send failed") ?: "Send failed"
                )
            }
            withContext(Dispatchers.Main) {
                sending = false
                note = ""
            }
        }
    }

    LazyColumn(
        modifier = modifier.fillMaxSize(),
        contentPadding = PaddingValues(
            start = UniSyncSpacing.screen,
            end = UniSyncSpacing.screen,
            top = 8.dp,
            bottom = 32.dp
        ),
        verticalArrangement = Arrangement.spacedBy(UniSyncSpacing.sectionGap)
    ) {
        item {
            SettingsGroup("Direct E2EE File Transfer", UniSyncIcons.Share) {
                Column(
                    modifier = Modifier.padding(vertical = 8.dp),
                    verticalArrangement = Arrangement.spacedBy(10.dp)
                ) {
                    Text(
                        "Send any size file directly to connected Circle devices with streaming BLAKE3 verification.",
                        style = MaterialTheme.typography.bodySmall,
                        color = c.text.secondary
                    )
                    if (recipients.isEmpty()) {
                        Text(
                            "No other devices are paired. Pair one in Circle before sending files.",
                            style = MaterialTheme.typography.bodyMedium,
                            color = c.text.tertiary
                        )
                    } else {
                        Text("Recipient", style = MaterialTheme.typography.labelLarge, color = c.text.primary)
                        recipients.forEach { peer ->
                            val selected = peer.deviceId == selectedPeerId
                            val state = when {
                                peer.connected -> peer.transportTier ?: "Direct"
                                peer.seenOnLan -> "Seen on LAN"
                                else -> "Offline"
                            }
                            OutlinedButton(
                                onClick = { chosenPeerId = peer.deviceId },
                                modifier = Modifier.fillMaxWidth()
                            ) {
                                Row(
                                    modifier = Modifier.fillMaxWidth(),
                                    horizontalArrangement = Arrangement.SpaceBetween,
                                    verticalAlignment = Alignment.CenterVertically
                                ) {
                                    Text(
                                        text = peer.deviceName,
                                        color = if (selected) c.accent.fg else c.text.primary
                                    )
                                    UniSyncPill(
                                        text = if (selected) "Selected · $state" else state,
                                        uppercase = false
                                    )
                                }
                            }
                        }
                        if (recipients.any { !it.connected }) {
                            Text(
                                "Sending to an offline device reconnects over LAN and iroh first.",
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
                            colors = ButtonDefaults.buttonColors(containerColor = c.accent.solid),
                            modifier = Modifier
                                .fillMaxWidth()
                                .height(48.dp)
                        ) {
                            Text(
                                when {
                                    sending -> "Preparing stream…"
                                    recipients.any { it.deviceId == selectedPeerId && !it.connected } ->
                                        "Reconnect and send"
                                    else -> "Pick & Send Files (Any Size)"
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
                            checked = autoAccept,
                            onCheckedChange = { enabled ->
                                autoAccept = enabled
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
                    "Transfers (${transfers.size})",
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
                                TextButton(onClick = { actions.transferFile(path, FileAction.OPEN) }) { Text("Open") }
                                TextButton(onClick = { actions.transferFile(path, FileAction.SAVE) }) { Text("Save as") }
                                TextButton(onClick = { actions.transferFile(path, FileAction.SHARE) }) { Text("Share") }
                                TextButton(onClick = { actions.transferFile(path, FileAction.COPY) }) { Text("Copy") }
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
                                colors = ButtonDefaults.buttonColors(containerColor = c.accent.solid)
                            ) { Text("Accept") }
                            TextButton(
                                onClick = {
                                    scope.launch(Dispatchers.IO) {
                                        runCatching { UniSyncBridge.declineTransfer(t.transferId, "Declined") }
                                    }
                                }
                            ) { Text("Decline", color = c.status.danger.fg) }
                        }
                        if (t.status == "transferring" || (t.direction == "outgoing" && t.status == "offered")) {
                            TextButton(
                                onClick = {
                                    scope.launch(Dispatchers.IO) {
                                        runCatching { UniSyncBridge.cancelTransfer(t.transferId, "Cancelled") }
                                    }
                                }
                            ) { Text("Cancel", color = c.status.danger.fg) }
                        }
                    }
                }
            }
        }
    }
}
