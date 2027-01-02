package org.unisync.android.ui

import android.animation.ValueAnimator
import androidx.activity.compose.BackHandler
import androidx.compose.animation.core.Animatable
import androidx.compose.animation.core.tween
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.background
import androidx.compose.material3.Button
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.remember
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.json.JSONObject
import org.unisync.android.nativebridge.PasteItem
import org.unisync.android.nativebridge.PeerInfo
import org.unisync.android.nativebridge.UniSyncBridge
import org.unisync.android.ui.components.ClipActionRow
import org.unisync.android.ui.components.SettingsDivider
import org.unisync.android.ui.components.LocalDockInset
import org.unisync.android.ui.components.asHeading
import org.unisync.android.ui.components.SettingRow
import org.unisync.android.ui.components.SettingsGroup
import org.unisync.android.ui.components.UniSyncIconButton
import org.unisync.android.ui.components.UniSyncIcons
import org.unisync.android.ui.screens.CopiedStackScreen
import org.unisync.android.ui.screens.MailCodesScreen
import org.unisync.android.ui.screens.QuickShelfScreen
import org.unisync.android.ui.screens.RemoteComputersScreen
import org.unisync.android.ui.screens.SpacesScreen
import org.unisync.android.ui.screens.WORK_SAFE_LABEL
import org.unisync.android.ui.screens.StorageControlsScreen
import org.unisync.android.ui.screens.TeamDispatchScreen
import org.unisync.android.ui.screens.TeamInboxScreen
import org.unisync.android.ui.screens.TeamsScreen
import org.unisync.android.ui.screens.VaultBackupScreen
import org.unisync.android.ui.state.ClipActions
import org.unisync.android.ui.theme.UniSyncSpacing
import org.unisync.android.ui.theme.UniSyncTheme

enum class WorkspacePage(val title: String) {
    MEMBERS("Teams & members"), INBOX("Team Inbox"), DISPATCH("Send to team"),
    SPACES("Spaces"), SHELF("Quick Shelf"), STACK("Copied Stack"),
    BACKUP("Encrypted backup"), MAIL("Email codes"), STORAGE("Storage & transfers"),
    COMPUTERS("Paired computers")
}

internal data class WorkspaceSummary(
    val inbox: Int = 0,
    val requests: Int = 0,
    val space: String? = null,
    val clipScope: String? = null,
    val mailPaused: Boolean = false
) {
    companion object {
        fun from(data: JSONObject) = WorkspaceSummary(
            inbox = data.optInt("offers") + data.optInt("unread"),
            requests = data.optInt("requests"),
            clipScope = data.optString("scope", "both").takeIf { data.optBoolean("spaces") },
            mailPaused = data.optBoolean("work_safe") || data.optBoolean("work_only"),
            space = when {
                !data.optBoolean("spaces") -> null
                data.optBoolean("work_safe") -> WORK_SAFE_LABEL
                data.optString("scope") == "work" -> "Work"
                data.optString("scope") == "personal" -> "Personal"
                else -> "Both"
            }
        )
    }
}

@Composable
internal fun HiddenWorkspace(reveal: () -> Unit) {
    val c = UniSyncTheme.colors
    Column(
        Modifier.fillMaxSize().background(c.surface.canvas).padding(UniSyncSpacing.screen),
        horizontalAlignment = Alignment.CenterHorizontally,
        verticalArrangement = Arrangement.spacedBy(12.dp, Alignment.CenterVertically)
    ) {
        Icon(UniSyncIcons.VisibilityOff, null, tint = c.accent.fg)
        Text("Content hidden", style = MaterialTheme.typography.titleLarge, color = c.text.primary)
        Text("Capture, sync and notifications keep their current settings.", color = c.text.secondary)
        Button(onClick = reveal) { Text("Show content") }
    }
}

@Composable
internal fun WorkspaceHome(
    summary: WorkspaceSummary,
    listState: LazyListState,
    open: (WorkspacePage) -> Unit
) {
    LazyColumn(
        state = listState, modifier = Modifier.fillMaxSize(),
        contentPadding = PaddingValues(
            start = UniSyncSpacing.screen, top = UniSyncSpacing.screen, end = UniSyncSpacing.screen,
            bottom = UniSyncSpacing.screen + LocalDockInset.current
        ),
        verticalArrangement = Arrangement.spacedBy(UniSyncSpacing.sectionGap)
    ) {
        item {
            SettingsGroup("Team", UniSyncIcons.Teams) {
                SettingRow("Teams & members", subtitle = if (summary.requests > 0) {
                    "Join requests · ${summary.requests}"
                } else "Create or join a team and manage access", onClick = { open(WorkspacePage.MEMBERS) })
                SettingRow("Team Inbox", subtitle = if (summary.inbox > 0) {
                    "Offers and unread deliveries · ${summary.inbox}"
                } else "Review offers separately from your clipboard", onClick = { open(WorkspacePage.INBOX) })
                SettingRow("Send to team", subtitle = "Send the same clips to everyone or choose clips by recipient",
                    onClick = { open(WorkspacePage.DISPATCH) })
            }
        }
        item {
            SettingsGroup("Clipboard tools", UniSyncIcons.Clipboard) {
                SettingRow("Spaces", subtitle = summary.space ?: "Separate personal and work clips",
                    onClick = { open(WorkspacePage.SPACES) })
                SettingRow("Quick Shelf", subtitle = "Find clips by device", onClick = { open(WorkspacePage.SHELF) })
                SettingRow("Copied Stack", subtitle = "Queue clips to paste in sequence",
                    onClick = { open(WorkspacePage.STACK) })
            }
        }
    }
}

@Composable
internal fun WorkspaceDetail(
    page: WorkspacePage,
    initialIds: List<String>,
    actions: ClipActions,
    hideContent: () -> Unit,
    onPairDevice: () -> Unit,
    onOpenTransfers: () -> Unit,
    back: () -> Unit
) {
    BackHandler(onBack = back)
    val motion = ValueAnimator.areAnimatorsEnabled()
    val opacity = remember(page, motion) { Animatable(if (motion) 0f else 1f) }
    LaunchedEffect(opacity) {
        if (motion) opacity.animateTo(1f, tween(180))
    }
    Column(Modifier.fillMaxSize().graphicsLayer { alpha = opacity.value }) {
        Row(Modifier.fillMaxWidth().padding(horizontal = 4.dp), verticalAlignment = Alignment.CenterVertically) {
            IconButton(onClick = back) { Icon(UniSyncIcons.ArrowBack, "Back") }
            Text(
                page.title,
                Modifier.weight(1f).asHeading(),
                style = MaterialTheme.typography.titleLarge,
                color = UniSyncTheme.colors.text.primary
            )
            UniSyncIconButton(
                icon = UniSyncIcons.VisibilityOff,
                contentDescription = "Hide content",
                onClick = hideContent,
                tint = UniSyncTheme.colors.text.secondary
            )
        }
        val content = Modifier.fillMaxWidth().weight(1f)
        when (page) {
            WorkspacePage.MEMBERS -> TeamsScreen(actions, content)
            WorkspacePage.INBOX -> TeamInboxScreen(actions, content)
            WorkspacePage.DISPATCH -> TeamDispatchScreen(actions, content, initialIds = initialIds)
            WorkspacePage.SPACES -> SpacesScreen(actions, content)
            WorkspacePage.SHELF -> QuickShelfScreen(actions, content)
            WorkspacePage.STACK -> CopiedStackScreen(actions, content, initialIds = initialIds)
            WorkspacePage.BACKUP -> VaultBackupScreen(actions, content)
            WorkspacePage.MAIL -> MailCodesScreen(actions, content)
            WorkspacePage.STORAGE -> StorageControlsScreen(actions, content, onOpenTransfers)
            WorkspacePage.COMPUTERS -> RemoteComputersScreen(actions, content, onPairDevice = onPairDevice)
        }
    }
}

@Composable
internal fun SyncClipMenu(item: PasteItem, peers: List<PeerInfo>, actions: ClipActions) {
    val targets = peers.filterNot { it.isSelf || it.deviceId in item.gatedPeerIds }
    if (targets.isEmpty()) return
    var expanded by remember { mutableStateOf(false) }
    var sending by remember { mutableStateOf(false) }
    val scope = rememberCoroutineScope()
    Box {
        ClipActionRow(
            if (sending) "Syncing…" else "Sync to device", UniSyncIcons.Circle,
            subtitle = if (item.isAttachment) "Syncs clip history. Use Share to send the original." else null,
            enabled = !sending, trailing = UniSyncIcons.Expand
        ) { expanded = true }
        DropdownMenu(expanded = expanded, onDismissRequest = { expanded = false }) {
            targets.forEach { peer ->
                DropdownMenuItem(text = {
                    Column {
                        Text(peer.deviceName)
                        Text(if (peer.connected) "Online" else "Offline",
                            style = MaterialTheme.typography.bodySmall, color = UniSyncTheme.colors.text.secondary)
                    }
                }, onClick = {
                    expanded = false
                    sending = true
                    scope.launch {
                        val result = withContext(Dispatchers.IO) {
                            runCatching {
                                UniSyncBridge.workspace("workspace.sync",
                                    JSONObject().put("item_id", item.id).put("device_id", peer.deviceId)
                                ).getBoolean("acknowledged")
                            }
                        }
                        sending = false
                        actions.message(result.fold(
                            onSuccess = { if (it) "History confirmed by ${peer.deviceName}" else "Waiting for ${peer.deviceName} to confirm" },
                            onFailure = { it.message ?: "Couldn’t sync this clip" }
                        ))
                    }
                })
            }
        }
    }
    SettingsDivider()
}
