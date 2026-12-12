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
import org.unisync.android.nativebridge.UniSyncBridge
import org.unisync.android.service.UniSyncForegroundService
import org.unisync.android.ui.components.uniSyncFieldColors
import org.unisync.android.ui.theme.UniSyncTheme
import java.math.RoundingMode

private const val DEFAULT_ANDROID_LIMIT_MIB = "10"
private val bytesPerMiB = 1_048_576.toBigDecimal()

private fun Long.asMiB(): String =
    toBigDecimal().divide(bytesPerMiB).stripTrailingZeros().toPlainString()

private fun String.asLimitBytes(): Long? = runCatching {
    require(length <= 40 && all { it in '0'..'9' || it == '.' || it == ',' })
    replace(',', '.').toBigDecimal().multiply(bytesPerMiB)
        .setScale(0, RoundingMode.DOWN).longValueExact().takeIf { it > 0 }
}.getOrNull()

private fun ClipboardDownloadPolicy.label(): String =
    if (mode == ClipboardDownloadMode.SIZE_LIMIT) "Up to ${limitBytes.asMiB()} MB"
    else mode.label

@Composable
internal fun ClipboardDownloadControls(automaticClipboardSync: Boolean = true) {
    val c = UniSyncTheme.colors
    val scope = rememberCoroutineScope()
    val version by UniSyncBridge.stateVersion.collectAsStateWithLifecycle()
    val engine by UniSyncForegroundService.engineState.collectAsStateWithLifecycle()
    var rules by remember { mutableStateOf<ClipboardDownloadPolicyState?>(null) }
    var modeDraft by rememberSaveable { mutableStateOf<ClipboardDownloadMode?>(null) }
    var limitDraft by rememberSaveable { mutableStateOf<String?>(null) }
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

    val mode = modeDraft ?: current.effective.mode
    val limit = limitDraft ?: listOf(current.effective, current.local)
        .firstOrNull { it.mode == ClipboardDownloadMode.SIZE_LIMIT }?.limitBytes?.asMiB()
        ?: DEFAULT_ANDROID_LIMIT_MIB
    val limitBytes = if (mode == ClipboardDownloadMode.SIZE_LIMIT) limit.asLimitBytes() else 0L
    val policy = limitBytes?.let { ClipboardDownloadPolicy(mode, it) }

    fun savePolicy(selected: ClipboardDownloadPolicy, applyToCircle: Boolean) {
        saving = true
        feedback = null
        scope.launch {
            val result = withContext(Dispatchers.IO) {
                runCatching { UniSyncBridge.setClipboardDownloadPolicy(selected, applyToCircle) }
            }
            result.onSuccess {
                rules = it
                modeDraft = null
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

    val limitDirty = mode == ClipboardDownloadMode.SIZE_LIMIT &&
        limitBytes != null &&
        (current.effective.mode != ClipboardDownloadMode.SIZE_LIMIT || current.effective.limitBytes != limitBytes)

    Column(Modifier.padding(vertical = 8.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
        val source = if (current.usesShared) "Paired devices" else "This device"
        Text("Active rule · ${current.effective.label()} · $source", style = MaterialTheme.typography.titleSmall)
        Text("Local rule · ${current.local.label()}", style = MaterialTheme.typography.bodySmall, color = c.text.secondary)
        Column(Modifier.selectableGroup()) {
            ClipboardDownloadMode.entries.forEach { option ->
                Row(
                    modifier = Modifier
                        .fillMaxWidth()
                        .heightIn(min = 48.dp)
                        .selectable(
                            selected = mode == option,
                            onClick = {
                                modeDraft = option
                                feedback = null
                                val nextBytes = if (option == ClipboardDownloadMode.SIZE_LIMIT) limit.asLimitBytes() else 0L
                                if (nextBytes != null) {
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
                    RadioButton(selected = mode == option, onClick = null, enabled = !saving)
                    Text(option.label, style = MaterialTheme.typography.bodyMedium)
                }
            }
        }
        if (mode == ClipboardDownloadMode.SIZE_LIMIT) {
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
                    label = { Text("Limit per clipboard item (MB)") },
                    singleLine = true,
                    isError = limitBytes == null,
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
                ClipboardDownloadMode.SIZE_LIMIT -> "Prepares text for Paste and downloads attachments when their combined size fits the limit."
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
        OutlinedButton(
            onClick = { save(applyToCircle = true) },
            enabled = policy != null && !saving,
            modifier = Modifier
                .fillMaxWidth()
                .heightIn(min = 48.dp)
        ) { Text("Apply to all paired devices", textAlign = TextAlign.Center) }
        (if (saving) "Saving rule…" else feedback)?.let {
            Text(it, style = MaterialTheme.typography.bodySmall, color = c.text.secondary)
        }
    }
}
