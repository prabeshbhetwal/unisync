package org.unisync.android.ui.screens

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.Icon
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
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.json.JSONObject
import org.unisync.android.nativebridge.UniSyncBridge
import org.unisync.android.service.UniSyncForegroundService
import org.unisync.android.ui.components.ConfirmDialog
import org.unisync.android.ui.components.SettingRow
import org.unisync.android.ui.components.SettingsGroup
import org.unisync.android.ui.components.UniSyncIcons
import org.unisync.android.ui.components.uniSyncFieldColors
import org.unisync.android.ui.state.ClipActions
import org.unisync.android.ui.state.formatBytes
import org.unisync.android.ui.theme.UniSyncSpacing
import org.unisync.android.ui.theme.UniSyncTheme

private fun storageNumber(raw: String, range: IntRange): Int? = raw.trim()
    .takeIf { it.all { ch -> ch in '0'..'9' } }
    ?.toIntOrNull()
    ?.takeIf { it in range }

internal data class RetentionPolicy(val days: Int, val limitMiB: Int) {
    companion object {
        fun parse(days: String, limit: String): RetentionPolicy? {
            return RetentionPolicy(
                storageNumber(days, 1..365) ?: return null,
                storageNumber(limit, 128..102400) ?: return null
            )
        }
    }
}

internal data class StorageSnapshot(
    val workSafe: Boolean,
    val clearSpace: String?,
    val policy: RetentionPolicy?,
    val database: Long?,
    val attachments: Long?,
    val cache: Long?,
    val received: Long?,
    val active: Int,
    val finished: Int,
    val failed: Int,
    val pairingLimit: Int
) {
    companion object {
        fun parse(data: JSONObject): StorageSnapshot {
            val workSafe = data.getBoolean("work_safe")
            val storage = if (workSafe) null else data.optJSONObject("storage")
            fun size(key: String) = storage?.optLong(key, -1L)?.takeIf { it >= 0L }
            val transfers = data.getJSONObject("transfers")
            return StorageSnapshot(
                workSafe,
                data.optString("clear_space").takeIf { !workSafe && (it == "Personal" || it == "Work") },
                data.optJSONObject("policy")?.let {
                    RetentionPolicy.parse(it.optString("media_ttl_days"), it.optString("max_storage_mb"))
                },
                size("database_bytes"), size("blobs_bytes"), size("clipboard_cache_bytes"),
                size("received_transfers_bytes"), transfers.getInt("active_count"),
                transfers.getInt("finished_count"), transfers.getInt("failed_count"),
                data.getInt("max_pairing_failures")
            )
        }
    }
}

internal data class LocalClearPreview(val space: String, val count: Int, private val token: String) {
    val title: String
        get() = "Clear $count unpinned ${if (count == 1) "clip" else "clips"} from $space?"

    fun confirmation() = JSONObject().put("confirm", true).put("token", token)

    companion object {
        fun parse(data: JSONObject, expectedSpace: String): LocalClearPreview {
            val space = data.getString("space")
            val count = data.getInt("count")
            val token = data.getString("token")
            require(space == expectedSpace && count >= 0 && token.length == 64)
            return LocalClearPreview(space, count, token)
        }
    }
}

private const val RETENTION_WARNING =
    "Cleanup applies to all Spaces on this device. It permanently removes old media and can remove older clips, including text, to meet the storage limit. Pinned, tagged and offline clips are exempt from trimming. Expiring clips still expire."

internal enum class StorageAction(val operation: String, val title: String, val warning: String) {
    SAVE("controls.set_policy", "Save policy", "Automatic cleanup will use these settings. $RETENTION_WARNING"),
    CLEAN("controls.run_gc", "Run cleanup", RETENTION_WARNING),
    CLEAR("controls.clear_finished_transfers", "Clear finished transfers",
        "This removes completed, declined, cancelled and failed transfers. Failed transfers lose their progress and can’t resume. Active transfers and saved files stay in place."),
    RESET("controls.reset_pairing_lockout", "Reset pairing lockout",
        "This clears the failed pairing attempts on this device. Existing pairings stay in place.");

    fun arguments(policy: RetentionPolicy? = null): JSONObject = JSONObject().apply {
        put("confirm", true)
        when (this@StorageAction) {
            SAVE -> {
                val settings = requireNotNull(policy)
                put("media_ttl_days", settings.days)
                put("max_storage_mb", settings.limitMiB)
            }
            CLEAR -> put("discard_failed", true)
            else -> Unit
        }
    }

    fun feedback(result: JSONObject): String = when (this) {
        SAVE -> "Storage policy saved"
        CLEAN -> if (result.getBoolean("wal_checkpointed")) "Storage cleanup complete"
            else "Cleanup finished, but the database checkpoint didn’t complete."
        CLEAR -> if (result.getInt("uncleared_count") > 0) "Some transfer entries could not be cleared."
            else "Finished transfers cleared"
        RESET -> "Pairing lockout reset"
    }
}

@Composable
fun StorageControlsScreen(
    actions: ClipActions,
    modifier: Modifier = Modifier,
    onOpenTransfers: () -> Unit = {}
) {
    val colors = UniSyncTheme.colors
    val scope = rememberCoroutineScope()
    val focus = LocalFocusManager.current
    val engineState by UniSyncForegroundService.engineState.collectAsStateWithLifecycle()
    val ready = engineState == UniSyncForegroundService.EngineState.READY
    var current by remember { mutableStateOf<StorageSnapshot?>(null) }
    var pending by remember { mutableStateOf<StorageAction?>(null) }
    var clearPreview by remember(ready) { mutableStateOf<LocalClearPreview?>(null) }
    var busy by remember { mutableStateOf(false) }
    var error by remember { mutableStateOf<String?>(null) }
    var daysDraft by rememberSaveable { mutableStateOf<String?>(null) }
    var limitDraft by rememberSaveable { mutableStateOf<String?>(null) }
    val days = daysDraft ?: current?.policy?.days?.toString().orEmpty()
    val limit = limitDraft ?: current?.policy?.limitMiB?.toString().orEmpty()
    val draft = RetentionPolicy.parse(days, limit)
    val dirty = draft != current?.policy

    fun request(action: StorageAction? = null) {
        if (!ready || busy) return
        busy = true
        error = null
        scope.launch {
            try {
                val (snapshot, message) = withContext(Dispatchers.IO) {
                    if (action == null) {
                        StorageSnapshot.parse(UniSyncBridge.workspace("controls.status")) to null
                    } else {
                        val result = UniSyncBridge.workspace(action.operation, action.arguments(draft))
                        StorageSnapshot.parse(result.getJSONObject("status")) to action.feedback(result)
                    }
                }
                current = snapshot
                if (action == StorageAction.SAVE) {
                    daysDraft = null
                    limitDraft = null
                }
                if (message != null) actions.message(message)
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (_: Exception) {
                error = if (action == null) "Couldn’t load storage settings. Try refreshing."
                    else "Couldn’t confirm the result. Refresh to check the current settings."
                actions.rejectFeedback()
            } finally {
                busy = false
            }
        }
    }

    fun clearHistory(confirmed: LocalClearPreview? = null) {
        val space = current?.clearSpace ?: return
        if (!ready || busy) return
        focus.clearFocus()
        busy = true
        error = null
        scope.launch {
            try {
                if (confirmed == null) {
                    val preview = withContext(Dispatchers.IO) {
                        LocalClearPreview.parse(UniSyncBridge.workspace("controls.preview_clear_unpinned_local"), space)
                    }
                    if (preview.count == 0) actions.message("No eligible clips in $space.")
                    else clearPreview = preview
                } else {
                    val result = withContext(Dispatchers.IO) {
                        UniSyncBridge.workspace("controls.clear_unpinned_local", confirmed.confirmation())
                    }
                    current = StorageSnapshot.parse(result.getJSONObject("status"))
                    actions.message("Cleared unpinned history from $space on this device.")
                }
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (_: Exception) {
                actions.rejectFeedback()
                actions.message("Couldn’t clear history. Refresh and review the current Space again.")
            } finally {
                busy = false
            }
        }
    }

    // Avoid recursively measuring files for every transfer progress callback.
    LaunchedEffect(ready) {
        if (ready) request() else {
            current = null
            pending = null
        }
    }

    clearPreview?.let { preview ->
        ConfirmDialog(
            title = preview.title,
            text = "This removes history only on this device, including tagged clips and offline copies. Pinned clips, one-time codes and other devices are unaffected. This can’t be undone.",
            confirmLabel = "Clear on this device",
            enabled = ready && !busy && current?.clearSpace == preview.space,
            onDismiss = { clearPreview = null },
            onConfirm = { clearHistory(preview) }
        )
    }

    pending?.let { action ->
        ConfirmDialog(
            title = "${action.title}?",
            text = action.warning,
            confirmLabel = action.title,
            enabled = ready && !busy,
            destructive = action != StorageAction.SAVE,
            onDismiss = { pending = null },
            onConfirm = { request(action) }
        )
    }

    Column(
        modifier.imePadding().verticalScroll(rememberScrollState()).padding(UniSyncSpacing.screen),
        verticalArrangement = Arrangement.spacedBy(UniSyncSpacing.sectionGap)
    ) {
        if (!ready) {
            Text("Storage controls are available when the vault is open.", color = colors.text.secondary)
            return@Column
        }
        if (busy) LinearProgressIndicator(modifier = Modifier.fillMaxWidth())
        error?.let { Text(it, color = colors.status.danger.fg) }
        SettingsGroup("On this device", UniSyncIcons.Storage) {
            current?.let { state ->
                if (!state.workSafe) {
                    fun size(bytes: Long?) = bytes?.let(::formatBytes) ?: "Unavailable"
                    SettingRow("Database", trailing = { Text(size(state.database)) })
                    SettingRow("Encrypted attachments", trailing = { Text(size(state.attachments)) })
                    SettingRow("Clipboard cache", trailing = { Text(size(state.cache)) })
                    state.received?.let { SettingRow("Received files", trailing = { Text(size(it)) }) }
                }
            }
            TextButton(onClick = { request() }, enabled = !busy) { Text("Refresh") }
        }
        val state = current ?: return@Column
        SettingsGroup("Vault retention", UniSyncIcons.Rules) {
            Column(Modifier.padding(vertical = 8.dp), verticalArrangement = Arrangement.spacedBy(10.dp)) {
                when {
                    state.workSafe -> Text("Turn off Work Safe to manage retention across all Spaces.")
                    state.policy == null -> Text("Saved storage settings are unreadable or unsupported. No settings were changed.")
                    else -> {
                        RetentionField("Keep media (days)", days, 1..365, !busy) { daysDraft = it }
                        RetentionField("Storage limit (MiB)", limit, 128..102400, !busy) { limitDraft = it }
                        Text(
                            "The limit applies to removable history and cache. Database size and received files are separate.",
                            style = MaterialTheme.typography.bodySmall, color = colors.text.secondary
                        )
                        Button(
                            onClick = { focus.clearFocus(); pending = StorageAction.SAVE },
                            enabled = !busy && dirty && draft != null, modifier = Modifier.fillMaxWidth()
                        ) { Text("Save policy") }
                        if (dirty) {
                            TextButton(enabled = !busy, onClick = { daysDraft = null; limitDraft = null }) {
                                Text("Discard changes")
                            }
                        }
                        Text(RETENTION_WARNING, style = MaterialTheme.typography.bodySmall, color = colors.text.secondary)
                        MaintenanceButton(StorageAction.CLEAN, !busy && !dirty) { pending = it }
                    }
                }
            }
        }
        SettingsGroup("Clipboard history", UniSyncIcons.LocalOnly) {
            when {
                state.workSafe -> SettingRow("Turn off Work Safe to clear history.")
                state.clearSpace == null -> SettingRow("Select Personal or Work in Spaces to clear history.")
                else -> {
                    SettingRow("${state.clearSpace} on this device", subtitle = "Pinned clips and one-time codes are kept.")
                    TextButton(
                        onClick = { clearHistory() },
                        enabled = !busy,
                        modifier = Modifier.fillMaxWidth().heightIn(min = 48.dp),
                        colors = ButtonDefaults.textButtonColors(contentColor = colors.status.danger.fg)
                    ) {
                        Icon(UniSyncIcons.Delete, contentDescription = null)
                        Text("Clear unpinned history…", Modifier.padding(start = 8.dp))
                    }
                }
            }
        }
        SettingsGroup("Transfer history", UniSyncIcons.Transfers) {
            SettingRow(
                "${state.finished} finished",
                subtitle = "${state.active} active · ${state.failed} failed",
                onClick = onOpenTransfers
            )
            MaintenanceButton(StorageAction.CLEAR, !busy && state.finished > 0) { pending = it }
        }
        SettingsGroup("Pairing security", UniSyncIcons.LocalOnly) {
            SettingRow("Pairing lockout", subtitle = "After ${state.pairingLimit} failed attempts, reset locally to pair again.")
            MaintenanceButton(StorageAction.RESET, !busy) { pending = it }
        }
    }
}

@Composable
private fun RetentionField(label: String, text: String, range: IntRange, enabled: Boolean, change: (String) -> Unit) {
    OutlinedTextField(
        value = text,
        onValueChange = change,
        label = { Text(label) },
        supportingText = { Text("${range.first}–${range.last}") },
        isError = storageNumber(text, range) == null,
        keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Number),
        enabled = enabled,
        singleLine = true,
        shape = RoundedCornerShape(8.dp),
        colors = uniSyncFieldColors(),
        modifier = Modifier.fillMaxWidth()
    )
}

@Composable
private fun MaintenanceButton(action: StorageAction, enabled: Boolean, select: (StorageAction) -> Unit) {
    OutlinedButton(
        onClick = { select(action) },
        enabled = enabled,
        colors = ButtonDefaults.outlinedButtonColors(contentColor = UniSyncTheme.colors.status.danger.fg),
        modifier = Modifier.fillMaxWidth().heightIn(min = 48.dp)
    ) { Text(action.title) }
}
