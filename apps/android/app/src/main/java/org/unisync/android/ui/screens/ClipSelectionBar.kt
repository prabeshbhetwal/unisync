package org.unisync.android.ui.screens

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Shape
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import org.unisync.android.nativebridge.PasteItem
import org.unisync.android.nativebridge.PeerInfo
import org.unisync.android.ui.components.FloatingDockRow
import org.unisync.android.ui.components.UniSyncIcons
import org.unisync.android.ui.state.ClipDropLogic
import org.unisync.android.ui.state.DropTarget
import org.unisync.android.ui.state.DropTargetKind
import org.unisync.android.ui.theme.UniSyncTheme

/** Android accepts a list of attachment URIs or a single joined text clip. */
internal fun canCopyTogether(clips: List<PasteItem>): Boolean =
    clips.isNotEmpty() && clips.all { it.isAttachment == clips.first().isAttachment }

/** Pure selection header and bottom action dock state helpers, unit-tested without Compose. */
internal object SelectionDockLogic {
    fun allPinned(clips: List<PasteItem>): Boolean = clips.isNotEmpty() && clips.all { it.isPinned }

    fun pinActionLabel(clips: List<PasteItem>): String = if (allPinned(clips)) "Unpin" else "Pin"

    fun pinContentDescription(clips: List<PasteItem>): String =
        if (allPinned(clips)) "Unpin selected clips" else "Pin selected clips"

    fun selectionSummary(visibleSelected: Int, totalSelected: Int): String {
        if (totalSelected <= 0) return "Select clips"
        val hidden = (totalSelected - visibleSelected).coerceAtLeast(0)
        return if (hidden > 0) "$visibleSelected selected · $hidden hidden" else "$visibleSelected selected"
    }

    /**
     * Top header shows Clear instead of All when every visible selectable clip is already chosen
     * (or when only hidden clips remain selected), avoiding redundant Clear + Done exit buttons.
     */
    fun showClearAction(visibleSelected: Int, totalSelected: Int, selectableCount: Int): Boolean =
        totalSelected > 0 && ((selectableCount > 0 && visibleSelected >= selectableCount) || visibleSelected == 0)

    fun buildMoreTargets(peers: List<PeerInfo>): List<DropTarget> =
        peers.filterNot { it.isSelf }.map {
            DropTarget(DropTargetKind.DEVICE, it.deviceName, deviceId = it.deviceId, online = it.connected)
        } + DropTarget(DropTargetKind.PASTE_QUEUE, "Paste Queue")
}

/**
 * Floating bottom bulk-action dock shown in selection mode in place of the navigation dock.
 * Every action has a visible label, >= 48 dp target, TalkBack semantics, and overflow routing
 * so nothing depends on dragging selected clips.
 */
@Composable
internal fun SelectionActionDock(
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
    val allPinned = SelectionDockLogic.allPinned(clips)
    val pinLabel = SelectionDockLogic.pinActionLabel(clips)
    var menuOpen by remember { mutableStateOf(false) }

    val labels = remember(pinLabel) { listOf("Copy", "Share", pinLabel, "Delete", "More") }
    FloatingDockRow(labels, modifier, onOpenShelf = null) { slotModifier, labelPadding, labelStyle, itemShape, _ ->
        SelectionDockButton(
            icon = UniSyncIcons.Copy,
            label = "Copy",
            actionDescription = "Copy selected clips",
            enabled = canCopy,
            tint = if (canCopy) c.text.primary else c.text.disabled,
            labelPadding = labelPadding,
            labelStyle = labelStyle,
            shape = itemShape,
            modifier = slotModifier,
            onClick = onCopy
        )
        SelectionDockButton(
            icon = UniSyncIcons.Share,
            label = "Share",
            actionDescription = "Share selected clips",
            enabled = any,
            tint = if (any) c.text.primary else c.text.disabled,
            labelPadding = labelPadding,
            labelStyle = labelStyle,
            shape = itemShape,
            modifier = slotModifier,
            onClick = onShare
        )
        SelectionDockButton(
            icon = UniSyncIcons.Pin,
            label = pinLabel,
            actionDescription = SelectionDockLogic.pinContentDescription(clips),
            enabled = any,
            active = allPinned,
            tint = when {
                !any -> c.text.disabled
                allPinned -> c.accent.fg
                else -> c.text.primary
            },
            labelPadding = labelPadding,
            labelStyle = labelStyle,
            shape = itemShape,
            modifier = slotModifier,
            onClick = { onSetPinned(!allPinned) }
        )
        SelectionDockButton(
            icon = UniSyncIcons.Delete,
            label = "Delete",
            actionDescription = "Delete selected clips",
            enabled = any,
            tint = if (any) c.status.danger.fg else c.text.disabled,
            labelPadding = labelPadding,
            labelStyle = labelStyle,
            shape = itemShape,
            modifier = slotModifier,
            onClick = onDelete
        )
        Box(modifier = slotModifier, contentAlignment = Alignment.Center) {
            SelectionDockButton(
                icon = UniSyncIcons.More,
                label = "More",
                actionDescription = "More for selected clips",
                enabled = any,
                tint = if (any) c.text.primary else c.text.disabled,
                labelPadding = labelPadding,
                labelStyle = labelStyle,
                shape = itemShape,
                modifier = if (slotModifier != Modifier) Modifier.fillMaxWidth() else Modifier,
                onClick = { menuOpen = true }
            )
            DropdownMenu(
                expanded = menuOpen,
                onDismissRequest = { menuOpen = false },
                containerColor = c.surface.floating,
                shape = RoundedCornerShape(16.dp),
                border = BorderStroke(1.dp, c.border.strong)
            ) {
                val targets = SelectionDockLogic.buildMoreTargets(peers)
                targets.forEach { target ->
                    val accepts = ClipDropLogic.acceptsDrop(target)
                    DropdownMenuItem(
                        modifier = Modifier.heightIn(min = 48.dp),
                        text = { Text("Send to ${target.label}" + if (accepts) "" else " · Offline") },
                        enabled = accepts,
                        onClick = {
                            menuOpen = false
                            onSendTo(target)
                        }
                    )
                }
                DropdownMenuItem(
                    modifier = Modifier.heightIn(min = 48.dp),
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

@Composable
private fun SelectionDockButton(
    icon: ImageVector,
    label: String,
    actionDescription: String,
    enabled: Boolean,
    tint: Color,
    labelPadding: Dp,
    labelStyle: TextStyle,
    shape: Shape,
    modifier: Modifier = Modifier,
    active: Boolean = false,
    onClick: () -> Unit
) {
    val c = UniSyncTheme.colors
    Column(
        modifier = modifier
            .heightIn(min = 52.dp)
            .widthIn(min = 48.dp)
            .clip(shape)
            .background(if (active && enabled) c.accent.subtle else Color.Transparent)
            .then(if (active && enabled) Modifier.border(1.dp, c.accent.border, shape) else Modifier)
            .clickable(enabled = enabled, role = Role.Button, onClick = onClick)
            .semantics { contentDescription = actionDescription }
            .padding(horizontal = labelPadding, vertical = 6.dp),
        horizontalAlignment = Alignment.CenterHorizontally,
        verticalArrangement = Arrangement.spacedBy(2.dp, Alignment.CenterVertically)
    ) {
        Icon(
            imageVector = icon,
            contentDescription = null,
            tint = tint,
            modifier = Modifier.size(22.dp)
        )
        Text(
            text = label,
            style = labelStyle,
            fontWeight = if (active) FontWeight.SemiBold else FontWeight.Medium,
            color = tint,
            maxLines = 1,
            softWrap = false,
            overflow = TextOverflow.Ellipsis,
            modifier = Modifier.clearAndSetSemantics {}
        )
    }
}
