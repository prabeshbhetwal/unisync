package org.unisync.android.ui.screens

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.RadioButton
import androidx.compose.material3.RadioButtonDefaults
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.unisync.android.nativebridge.ClipboardDownloadMode
import org.unisync.android.nativebridge.ClipboardDownloadPolicy
import org.unisync.android.nativebridge.ClipboardDownloadPolicyState
import org.unisync.android.nativebridge.DEFAULT_LIMIT_BYTES
import org.unisync.android.nativebridge.UNLIMITED_ATTACHMENT_BYTES
import org.unisync.android.nativebridge.UniSyncBridge
import org.unisync.android.nativebridge.asLimitBytes
import org.unisync.android.nativebridge.asMiB
import org.unisync.android.service.UniSyncForegroundService
import org.unisync.android.ui.components.ConfirmDialog
import org.unisync.android.ui.components.announced
import org.unisync.android.ui.components.uniSyncFieldColors
import org.unisync.android.ui.theme.UniSyncTheme

private fun ClipboardDownloadPolicy.label(): String =
    if (unlimited) "Text + attachments · Unlimited"
    else if (mode == ClipboardDownloadMode.SIZE_LIMIT) "Up to ${limitBytes.asMiB()} MB"
    else mode.label

@Composable
internal fun ClipboardDownloadControls(automaticClipboardSync: Boolean = true) {
    val c = UniSyncTheme.colors
    val scope = rememberCoroutineScope()
    val version by UniSyncBridge.stateVersion.collectAsStateWithLifecycle()
    val engine by UniSyncForegroundService.engineState.collectAsStateWithLifecycle()
    var rules by remember { mutableStateOf<ClipboardDownloadPolicyState?>(null) }
    var saving by remember { mutableStateOf(false) }
    var feedback by remember { mutableStateOf<String?>(null) }
    var retry by remember { mutableIntStateOf(0) }

    LaunchedEffect(version, engine, retry) {
        if (engine != UniSyncForegroundService.EngineState.READY) {
            rules = null
            return@LaunchedEffect
        }
        rules = withContext(Dispatchers.IO) { runCatching { UniSyncBridge.clipboardDownloadPolicy() }.getOrNull() }
    }

    val current = rules
    if (current == null) {
        Column(Modifier.padding(vertical = 8.dp)) {
            Text(
                if (engine == UniSyncForegroundService.EngineState.STARTING) "Waiting for sync to start…"
                else "Clipboard download settings are unavailable.",
                style = MaterialTheme.typography.bodySmall,
                color = c.text.secondary
            )
            if (engine == UniSyncForegroundService.EngineState.READY) {
                OutlinedButton(onClick = { retry++ }, modifier = Modifier.heightIn(min = 48.dp)) { Text("Retry") }
            }
        }
        return
    }

    var limitDraft by rememberSaveable(current.effective) { mutableStateOf<String?>(null) }
    var lastLimit by rememberSaveable { mutableStateOf(DEFAULT_LIMIT_BYTES) }
    val mode = current.effective.mode
    val limited = !current.effective.unlimited
    val limit = limitDraft ?: listOf(current.effective, current.local)
        .firstOrNull { it.mode == ClipboardDownloadMode.SIZE_LIMIT && !it.unlimited }?.limitBytes?.asMiB()
        ?: lastLimit.asMiB()
    val limitBytes = when {
        mode != ClipboardDownloadMode.SIZE_LIMIT -> 0L
        !limited -> UNLIMITED_ATTACHMENT_BYTES
        else -> limit.asLimitBytes()
    }
    val policy = limitBytes?.let { ClipboardDownloadPolicy(mode, it) }

    fun savePolicy(selected: ClipboardDownloadPolicy, applyToCircle: Boolean) {
        saving = true
        feedback = null
        scope.launch {
            val result = withContext(Dispatchers.IO) {
                runCatching { UniSyncBridge.setClipboardDownloadPolicy(selected, applyToCircle) }
            }
            result.onSuccess {
                if (mode == ClipboardDownloadMode.SIZE_LIMIT && limited) {
                    lastLimit = current.effective.limitBytes
                }
                rules = it
                limitDraft = null
                feedback = if (applyToCircle) "Rule shared with your paired devices." else "Rule saved for this device."
            }.onFailure { feedback = "Couldn't save the rule. Try again." }
            saving = false
        }
    }

    fun save(applyToCircle: Boolean) {
        val selected = policy ?: return
        savePolicy(selected, applyToCircle)
    }

    val limitDirty = limitBytes != null && current.effective.limitBytes != limitBytes
    var confirmingCircle by rememberSaveable { mutableStateOf(false) }
    if (confirmingCircle) {
        ConfirmDialog(
            title = "Apply to all paired devices?",
            text = "This replaces the download rule on all your paired devices with “${policy?.label().orEmpty()}”.",
            confirmLabel = "Apply to all",
            onConfirm = { save(applyToCircle = true) },
            onDismiss = { confirmingCircle = false },
            destructive = false
        )
    }

    Column(Modifier.padding(vertical = 8.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
        val source = if (current.usesShared) "Paired devices" else "This device"
        Column(Modifier.selectableGroup()) {
            ClipboardDownloadMode.entries.forEach { option ->
                Row(
                    modifier = Modifier
                        .fillMaxWidth()
                        .heightIn(min = 48.dp)
                        .selectable(
                            selected = mode == option,
                            onClick = {
                                if (mode != option) {
                                    val nextBytes = if (option == ClipboardDownloadMode.SIZE_LIMIT) {
                                        limit.asLimitBytes() ?: DEFAULT_LIMIT_BYTES
                                    } else 0L
                                    savePolicy(ClipboardDownloadPolicy(option, nextBytes), applyToCircle = false)
                                }
                            },
                            enabled = !saving,
                            role = Role.RadioButton
                        )
                        .padding(vertical = 10.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(12.dp)
                ) {
                    RadioButton(
                        selected = mode == option,
                        onClick = null,
                        enabled = !saving,
                        colors = RadioButtonDefaults.colors(unselectedColor = c.border.control)
                    )
                    Text(option.label, style = MaterialTheme.typography.bodyMedium)
                }
            }
        }
        if (mode == ClipboardDownloadMode.SIZE_LIMIT) {
            Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
                Text("Set a custom limit", modifier = Modifier.weight(1f))
                Switch(
                    checked = limited,
                    enabled = !saving,
                    onCheckedChange = { enabled ->
                        val bytes = if (enabled) {
                            limit.asLimitBytes() ?: DEFAULT_LIMIT_BYTES
                        } else UNLIMITED_ATTACHMENT_BYTES
                        savePolicy(ClipboardDownloadPolicy(mode, bytes), applyToCircle = false)
                    }
                )
            }
        }
        if (mode == ClipboardDownloadMode.SIZE_LIMIT && limited) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp)
            ) {
                OutlinedTextField(
                    value = limit,
                    onValueChange = {
                        limitDraft = it
                        feedback = null
                    },
                    label = { Text("Size limit (MB)") },
                    singleLine = true,
                    isError = limitBytes == null,
                    supportingText = if (limitBytes == null) {
                        { Text("Enter a positive size within the supported range.") }
                    } else null,
                    keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Decimal),
                    colors = uniSyncFieldColors(),
                    enabled = !saving,
                    modifier = Modifier.weight(1f)
                )
                if (limitDirty) {
                    OutlinedButton(
                        onClick = { save(applyToCircle = false) },
                        enabled = !saving,
                        modifier = Modifier.heightIn(min = 48.dp)
                    ) { Text("Save") }
                }
            }
        }
        Text(
            when (mode) {
                ClipboardDownloadMode.OFF -> "Incoming items stay in history. Download is available on each attachment."
                ClipboardDownloadMode.TEXT_ONLY -> "Text is ready for Paste when UniSync can check for a newer local copy."
                ClipboardDownloadMode.SIZE_LIMIT -> if (limited) {
                    "Downloads attachments when their combined size fits the limit."
                } else {
                    "Unlimited by size. Large attachments can use more data and storage."
                }
            },
            style = MaterialTheme.typography.bodySmall,
            color = c.text.secondary
        )
        if (mode != ClipboardDownloadMode.OFF) {
            Text(
                if (automaticClipboardSync) {
                    "With your usual keyboard, Android 10 and later let UniSync check your clipboard while the app is in focus."
                } else {
                    "Automatic clipboard sync is off on this device. Attachment download rules still apply, while automatic Paste is paused."
                },
                style = MaterialTheme.typography.bodySmall,
                color = c.text.secondary
            )
        }
        Text("Applies to: $source", style = MaterialTheme.typography.labelLarge)
        OutlinedButton(
            onClick = { confirmingCircle = true },
            enabled = policy != null && !saving,
            modifier = Modifier
                .fillMaxWidth()
                .heightIn(min = 48.dp)
        ) { Text("Apply to all paired devices", textAlign = TextAlign.Center) }
        (if (saving) "Saving rule…" else feedback)?.let {
            Text(it, modifier = Modifier.announced(), style = MaterialTheme.typography.bodySmall, color = c.text.secondary)
        }
    }
}
