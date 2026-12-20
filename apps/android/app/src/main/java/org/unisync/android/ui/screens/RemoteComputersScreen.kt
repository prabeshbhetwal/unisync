package org.unisync.android.ui.screens

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.MaterialTheme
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
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.json.JSONObject
import org.unisync.android.nativebridge.UniSyncBridge
import org.unisync.android.ui.components.PillStyle
import org.unisync.android.ui.components.SettingRow
import org.unisync.android.ui.components.SettingsDivider
import org.unisync.android.ui.components.SettingsGroup
import org.unisync.android.ui.components.UniSyncCard
import org.unisync.android.ui.components.UniSyncIcons
import org.unisync.android.ui.components.UniSyncPill
import org.unisync.android.ui.components.UniSyncSwitch
import org.unisync.android.ui.state.ClipActions
import org.unisync.android.ui.theme.UniSyncTheme

private val DefaultRemoteTransport = WorkspaceTransport { operation, args ->
    UniSyncBridge.workspace(operation, args)
}

/** Repository over the `remote.*` FFI surface (REMOTE_AND_SHARE.md). */
internal class RemoteRepository(
    private val transport: WorkspaceTransport = DefaultRemoteTransport
) {
    private suspend fun invoke(operation: String, args: JSONObject = JSONObject()): JSONObject =
        withContext(Dispatchers.IO) { transport.call(operation, args) }

    suspend fun listHosts(): List<RemoteHost> =
        RemoteComputersLogic.parseHosts(invoke("remote.listHosts"))

    suspend fun fetchHost(deviceId: String): RemoteChangeResponse =
        RemoteComputersLogic.parseResponse(invoke("remote.fetchHost", JSONObject().put("device_id", deviceId)))

    suspend fun requestChange(change: JSONObject): RemoteChangeResponse =
        RemoteComputersLogic.parseResponse(invoke("remote.requestChange", change))
}

/**
 * PRO-86 Wave 2 — opt-in paired computers. Lists paired personal Mac/Windows/Linux
 * computers; tapping one opens its OS-specific remote settings. Controls are editable
 * ONLY for granted scopes; local-only statuses are strictly read-only; offline computers
 * show truthful last-known state behind an offline banner.
 */
@Composable
internal fun RemoteComputersScreen(
    actions: ClipActions,
    modifier: Modifier = Modifier,
    repository: RemoteRepository = remember { RemoteRepository() }
) {
    val c = UniSyncTheme.colors
    var hosts by remember { mutableStateOf<List<RemoteHost>?>(null) }
    var loadFailed by remember { mutableStateOf(false) }
    var selectedId by remember { mutableStateOf<String?>(null) }

    LaunchedEffect(Unit) {
        runCatching { repository.listHosts() }
            .onSuccess { hosts = it }
            .onFailure { loadFailed = true }
    }

    val selected = hosts.orEmpty().firstOrNull { it.deviceId == selectedId }
    if (selected != null) {
        RemoteComputerDetail(
            host = selected,
            repository = repository,
            onMessage = { actions.message(it) },
            onBack = { selectedId = null },
            modifier = modifier
        )
        return
    }

    Column(
        modifier = modifier
            .fillMaxSize()
            .verticalScroll(rememberScrollState())
            .padding(16.dp),
        verticalArrangement = Arrangement.spacedBy(12.dp)
    ) {
        Text(
            "Computers you paired personally can be adjusted from here. " +
                "The computer always decides what this phone may change.",
            style = MaterialTheme.typography.bodySmall,
            color = c.text.secondary
        )
        when {
            loadFailed -> Text(
                "Could not load paired computers.",
                style = MaterialTheme.typography.bodyMedium,
                color = c.status.danger.fg
            )
            hosts == null -> Text(
                "Loading…",
                style = MaterialTheme.typography.bodyMedium,
                color = c.text.secondary
            )
            hosts.orEmpty().isEmpty() -> Text(
                "No paired computers. Pair a Mac, PC or Linux machine from your Circle to see it here.",
                style = MaterialTheme.typography.bodyMedium,
                color = c.text.secondary
            )
            else -> SettingsGroup("Paired computers", UniSyncIcons.Computer) {
                hosts.orEmpty().forEachIndexed { index, host ->
                    if (index > 0) SettingsDivider()
                    SettingRow(
                        title = host.hostName.ifBlank { "Computer" },
                        subtitle = buildString {
                            append(host.platform?.displayName ?: "Computer")
                            append(if (host.online) " · Online" else " · Offline")
                            if (!host.authorized) append(" · Not granted")
                        },
                        onClick = { selectedId = host.deviceId },
                        trailing = {
                            UniSyncPill(
                                text = if (host.online) "Online" else "Offline",
                                style = if (host.online) PillStyle.SUCCESS else PillStyle.NEUTRAL
                            )
                        }
                    )
                }
            }
        }
    }
}

@Composable
private fun RemoteComputerDetail(
    host: RemoteHost,
    repository: RemoteRepository,
    onMessage: (String) -> Unit,
    onBack: () -> Unit,
    modifier: Modifier = Modifier
) {
    val c = UniSyncTheme.colors
    val scope = rememberCoroutineScope()
    var snapshot by remember(host.deviceId) { mutableStateOf(host.snapshot) }
    var busy by remember { mutableStateOf(false) }
    var banner by remember(host.deviceId) { mutableStateOf<String?>(null) }

    fun refresh() {
        scope.launch {
            runCatching { repository.fetchHost(host.deviceId) }
                .onSuccess { response -> response.snapshot?.let { snapshot = it } }
        }
    }

    fun send(change: JSONObject) {
        if (busy) return
        busy = true
        banner = null
        scope.launch {
            runCatching { repository.requestChange(change) }
                .onSuccess { response ->
                    // Only `confirmed` with a fresh snapshot confirms a change.
                    if (RemoteComputersLogic.isConfirmed(response)) {
                        snapshot = response.snapshot
                        onMessage(RemoteComputersLogic.statusMessage(response))
                    } else {
                        banner = RemoteComputersLogic.statusMessage(response)
                        response.snapshot?.let { snapshot = it }
                        refresh() // refresh before retrying an ambiguous change
                    }
                }
                .onFailure { banner = it.message ?: "Change failed" }
            busy = false
        }
    }

    LaunchedEffect(host.deviceId) { refresh() }

    val snap = snapshot
    val online = snap?.online ?: host.online
    val platform = snap?.platform ?: host.platform

    Column(
        modifier = modifier
            .fillMaxSize()
            .verticalScroll(rememberScrollState())
            .padding(16.dp),
        verticalArrangement = Arrangement.spacedBy(12.dp)
    ) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            TextButton(onClick = onBack) { Text("‹ Computers") }
            Spacer(Modifier.weight(1f))
            platform?.let {
                UniSyncPill(text = it.chipLabel, style = PillStyle.NEUTRAL, uppercase = false)
            }
        }

        Text(
            snap?.hostName?.ifBlank { null } ?: host.hostName.ifBlank { "Computer" },
            style = MaterialTheme.typography.titleLarge,
            fontWeight = FontWeight.SemiBold,
            color = c.text.primary
        )

        if (!online) {
            UniSyncCard(containerColor = c.surface.recess, borderColor = c.border.subtle) {
                Text(
                    "Offline — showing last known state. Controls are read-only until the computer reconnects.",
                    style = MaterialTheme.typography.bodySmall,
                    color = c.text.secondary
                )
            }
        }
        banner?.let {
            UniSyncCard(containerColor = c.surface.recess, borderColor = c.border.subtle) {
                Text(it, style = MaterialTheme.typography.bodySmall, color = c.status.warning.fg)
            }
        }
        if (snap != null && !snap.authorized) {
            UniSyncCard(containerColor = c.surface.recess, borderColor = c.border.subtle) {
                Text(
                    "This phone has no grant from the computer. Grant access on the computer to enable controls.",
                    style = MaterialTheme.typography.bodySmall,
                    color = c.text.secondary
                )
            }
        }

        SettingsGroup("Remote controls", UniSyncIcons.Settings) {
            // Startup — editable only with the `startup` scope.
            val startup = snap?.startupEnabled
            SettingRow(
                title = "Launch at startup",
                subtitle = when {
                    snap == null -> "Unavailable"
                    !snap.grantedScopes.contains(RemoteScope.STARTUP) -> "Not granted by this computer"
                    startup == null -> "Unavailable"
                    else -> null
                },
                trailing = {
                    UniSyncSwitch(
                        checked = startup == true,
                        enabled = RemoteComputersLogic.canEdit(snap, RemoteScope.STARTUP) && startup != null && !busy,
                        onCheckedChange = { value ->
                            send(RemoteComputersLogic.buildBooleanChange(host.deviceId, "set_startup", value))
                        }
                    )
                }
            )
            SettingsDivider()
            // Work Safe — editable only with the `work_safe` scope.
            val workSafe = snap?.workSafe
            SettingRow(
                title = "Work Safe",
                subtitle = when {
                    snap == null -> "Unavailable"
                    !snap.grantedScopes.contains(RemoteScope.WORK_SAFE) -> "Not granted by this computer"
                    workSafe == null -> "Unavailable"
                    else -> if (workSafe) "Personal clips stay off this computer" else "All spaces sync"
                },
                trailing = {
                    UniSyncSwitch(
                        checked = workSafe == true,
                        enabled = RemoteComputersLogic.canEdit(snap, RemoteScope.WORK_SAFE) && workSafe != null && !busy,
                        onCheckedChange = { value ->
                            send(RemoteComputersLogic.buildBooleanChange(host.deviceId, "set_work_safe", value))
                        }
                    )
                }
            )
            SettingsDivider()
            // Automatic clipboard sync — editable only with the `sync_policy` scope.
            val autoSync = snap?.autoSync
            SettingRow(
                title = "Automatic clipboard sync",
                subtitle = when {
                    snap == null -> "Unavailable"
                    !snap.grantedScopes.contains(RemoteScope.SYNC_POLICY) -> "Not granted by this computer"
                    autoSync == null -> "Unavailable"
                    else -> null
                },
                trailing = {
                    UniSyncSwitch(
                        checked = autoSync == true,
                        enabled = RemoteComputersLogic.canEdit(snap, RemoteScope.SYNC_POLICY) && autoSync != null && !busy,
                        onCheckedChange = { value ->
                            send(RemoteComputersLogic.buildBooleanChange(host.deviceId, "set_auto_sync", value))
                        }
                    )
                }
            )
        }

        // Hotkeys — editable only with the `hotkeys` scope, from the advertised preset list.
        if (snap != null && RemoteScope.HOTKEYS in snap.grantedScopes && snap.availableHotkeyPresets.isNotEmpty()) {
            SettingsGroup("Hotkeys", UniSyncIcons.Keyboard) {
                HotkeyPresetRow(
                    current = snap.hotkeyPreset,
                    presets = snap.availableHotkeyPresets,
                    enabled = RemoteComputersLogic.canEdit(snap, RemoteScope.HOTKEYS) && !busy,
                    onSelect = { preset ->
                        send(RemoteComputersLogic.buildHotkeyChange(host.deviceId, preset))
                    }
                )
            }
        }

        // Incoming rules — editable only with the `sync_policy` scope.
        if (snap != null && RemoteScope.SYNC_POLICY in snap.grantedScopes && snap.incomingMode != null) {
            SettingsGroup("Incoming clips", UniSyncIcons.Transfers) {
                IncomingPolicyRow(
                    mode = snap.incomingMode,
                    enabled = RemoteComputersLogic.canEdit(snap, RemoteScope.SYNC_POLICY) && !busy,
                    onSelect = { mode ->
                        // Zero bytes with off/text_only; the upper endpoint means unlimited.
                        val bytes = if (mode == IncomingMode.SIZE_LIMIT) snap.limitBytes ?: 9007199254740991L else 0L
                        send(RemoteComputersLogic.buildIncomingPolicyChange(host.deviceId, mode, bytes))
                    }
                )
            }
        }

        // Diagnostics — display session + local-only indicators, strictly read-only.
        if (RemoteComputersLogic.localOnlyVisible(snap) && snap != null) {
            SettingsGroup("On this computer", UniSyncIcons.Computer) {
                if (RemoteComputersLogic.displaySessionVisible(snap)) {
                    val session = snap.displaySession
                    if (session != null && session != "native" && session != "unknown") {
                        SettingRow(
                            title = "Display session",
                            trailing = {
                                UniSyncPill(
                                    text = if (session == "wayland") "Wayland" else "X11",
                                    style = PillStyle.INFO,
                                    uppercase = false
                                )
                            }
                        )
                        SettingsDivider()
                    }
                }
                val chip = platform?.chipLabel ?: "On computer"
                snap.localOnlyStatuses.forEachIndexed { index, status ->
                    if (index > 0) SettingsDivider()
                    SettingRow(
                        title = status.capability.label,
                        subtitle = when (status.enabled) {
                            true -> "Enabled"
                            false -> "Disabled"
                            null -> "Unavailable"
                        },
                        trailing = {
                            UniSyncPill(text = chip, style = PillStyle.NEUTRAL, uppercase = false)
                        }
                    )
                }
                Text(
                    "Managed on the computer — always read-only here.",
                    style = MaterialTheme.typography.bodySmall,
                    color = c.text.secondary,
                    modifier = Modifier.padding(top = 4.dp)
                )
            }
        }
    }
}

@Composable
private fun HotkeyPresetRow(
    current: String?,
    presets: List<String>,
    enabled: Boolean,
    onSelect: (String) -> Unit
) {
    var expanded by remember { mutableStateOf(false) }
    SettingRow(
        title = "Hotkey preset",
        subtitle = current ?: "Choose a preset",
        onClick = if (enabled) ({ expanded = true }) else null,
        trailing = {
            DropdownMenu(expanded = expanded, onDismissRequest = { expanded = false }) {
                presets.forEach { preset ->
                    DropdownMenuItem(
                        text = { Text(preset) },
                        onClick = {
                            expanded = false
                            if (preset != current) onSelect(preset)
                        }
                    )
                }
            }
            UniSyncPill(
                text = current ?: "—",
                style = if (current != null) PillStyle.ACCENT else PillStyle.NEUTRAL,
                uppercase = false
            )
        }
    )
}

@Composable
private fun IncomingPolicyRow(
    mode: IncomingMode?,
    enabled: Boolean,
    onSelect: (IncomingMode) -> Unit
) {
    Column {
        Text(
            "Incoming clips",
            style = MaterialTheme.typography.bodyMedium,
            color = UniSyncTheme.colors.text.primary
        )
        Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            IncomingMode.entries.forEach { option ->
                val selected = mode == option
                TextButton(
                    enabled = enabled && !selected,
                    onClick = { onSelect(option) }
                ) {
                    Text(option.label)
                }
            }
        }
    }
}
