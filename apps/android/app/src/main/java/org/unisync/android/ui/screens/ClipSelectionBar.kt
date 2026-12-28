package org.unisync.android.ui.screens

import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import org.unisync.android.nativebridge.PasteItem
import org.unisync.android.nativebridge.PeerInfo
import org.unisync.android.ui.components.UniSyncIconButton
import org.unisync.android.ui.components.UniSyncIcons
import org.unisync.android.ui.state.ClipDropLogic
import org.unisync.android.ui.state.DropTarget
import org.unisync.android.ui.state.DropTargetKind
import org.unisync.android.ui.theme.UniSyncTheme

/** Text joins into one clip. A file or image can only be copied by itself. */
internal fun canCopyTogether(clips: List<PasteItem>): Boolean =
    clips.size == 1 || clips.isNotEmpty() && clips.none { it.isAttachment }

/** Buttons for the selected clips, so nothing depends on dragging them. */
@Composable
internal fun ClipSelectionBar(
    clips: List<PasteItem>,
    peers: List<PeerInfo>,
    onCopy: () -> Unit,
    onShare: () -> Unit,
    onSetPinned: (Boolean) -> Unit,
    onDelete: () -> Unit,
    onSendTo: (DropTarget) -> Unit,
    onSendToTeam: () -> Unit,
    modifier: Modifier = Modifier
) {
    val c = UniSyncTheme.colors
    val any = clips.isNotEmpty()
    val canCopy = canCopyTogether(clips)
    val allPinned = any && clips.all { it.isPinned }
    var menuOpen by remember { mutableStateOf(false) }
    Row(
        modifier = modifier.fillMaxWidth().padding(horizontal = 4.dp),
        verticalAlignment = Alignment.CenterVertically
    ) {
        fun tint(enabled: Boolean) = if (enabled) c.text.primary else c.text.disabled
        UniSyncIconButton(UniSyncIcons.Copy, "Copy selected clips", onCopy, tint = tint(canCopy), enabled = canCopy)
        UniSyncIconButton(UniSyncIcons.Share, "Share selected clips", onShare, tint = tint(any), enabled = any)
        UniSyncIconButton(
            UniSyncIcons.Pin,
            if (allPinned) "Unpin selected clips" else "Pin selected clips",
            { onSetPinned(!allPinned) },
            tint = if (allPinned) c.accent.fg else tint(any),
            enabled = any
        )
        UniSyncIconButton(
            UniSyncIcons.Delete,
            "Remove selected clips",
            onDelete,
            tint = if (any) c.status.danger.fg else c.text.disabled,
            enabled = any
        )
        Box {
            UniSyncIconButton(UniSyncIcons.More, "More for selected clips", { menuOpen = true }, tint = tint(any), enabled = any)
            DropdownMenu(expanded = menuOpen, onDismissRequest = { menuOpen = false }) {
                val targets = peers.filterNot { it.isSelf }.map {
                    DropTarget(DropTargetKind.DEVICE, it.deviceName, deviceId = it.deviceId, online = it.connected)
                } + DropTarget(DropTargetKind.PASTE_QUEUE, "Paste Queue")
                targets.forEach { target ->
                    val accepts = ClipDropLogic.acceptsDrop(target)
                    DropdownMenuItem(
                        text = { Text("Send to ${target.label}" + if (accepts) "" else " · Offline") },
                        enabled = accepts,
                        onClick = {
                            menuOpen = false
                            onSendTo(target)
                        }
                    )
                }
                DropdownMenuItem(
                    text = { Text("Send to Team") },
                    onClick = {
                        menuOpen = false
                        onSendToTeam()
                    }
                )
            }
        }
    }
}
