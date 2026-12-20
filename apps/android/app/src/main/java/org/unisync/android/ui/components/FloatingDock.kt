package org.unisync.android.ui.components

import androidx.compose.animation.animateColorAsState
import androidx.compose.animation.core.animateDpAsState
import androidx.compose.animation.core.tween
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.draganddrop.dragAndDropTarget
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draganddrop.DragAndDropEvent
import androidx.compose.ui.draganddrop.DragAndDropTarget
import androidx.compose.ui.draganddrop.toAndroidDragEvent
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import org.unisync.android.ui.state.ClipDropLogic
import org.unisync.android.ui.state.DropTarget
import org.unisync.android.ui.state.DropTargetKind
import org.unisync.android.ui.theme.UniSyncTheme

/**
 * PRO-86 Wave 2 — floating frosted dock.
 * Four quiet destinations (Clips, Codes, Transfers, Settings); the active tab smoothly
 * expands to reveal its label. The trailing handle opens the pull-up Quick Shelf.
 */
enum class DockTab(val label: String) {
    CLIPS("Clips"),
    CODES("Codes"),
    TRANSFERS("Transfers"),
    SETTINGS("Settings");

    val selectedIcon: ImageVector
        get() = when (this) {
            CLIPS -> UniSyncIcons.Clipboard
            CODES -> UniSyncIcons.OtpKey
            TRANSFERS -> UniSyncIcons.Transfers
            SETTINGS -> UniSyncIcons.Settings
        }

    val unselectedIcon: ImageVector
        get() = when (this) {
            CLIPS -> UniSyncIcons.ClipboardOutlined
            CODES -> UniSyncIcons.OtpKey
            TRANSFERS -> UniSyncIcons.TransfersOutlined
            SETTINGS -> UniSyncIcons.SettingsOutlined
        }
}

/** Pure dock navigation rules, unit-tested without Compose. */
object DockNavigationLogic {
    /** Dock order is fixed; the Teams junk-drawer tab is gone (its pages live in the Quick Shelf). */
    val orderedTabs: List<DockTab> = listOf(DockTab.CLIPS, DockTab.CODES, DockTab.TRANSFERS, DockTab.SETTINGS)

    /** Selecting the already-active dock tab scrolls that screen to the top instead of navigating. */
    fun isReselect(selected: DockTab, tapped: DockTab): Boolean = selected == tapped
}

@Composable
fun FloatingDock(
    selected: DockTab?,
    onSelect: (DockTab) -> Unit,
    onOpenShelf: () -> Unit,
    modifier: Modifier = Modifier,
    shelfBadge: Int = 0
) {
    val c = UniSyncTheme.colors
    Row(
        modifier = modifier
            .clip(RoundedCornerShape(28.dp))
            .background(c.surface.floating)
            .border(1.dp, c.border.default, RoundedCornerShape(28.dp))
            .padding(horizontal = 8.dp, vertical = 6.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(4.dp)
    ) {
        DockNavigationLogic.orderedTabs.forEach { tab ->
            DockItem(
                tab = tab,
                selected = tab == selected,
                badge = 0,
                onClick = { onSelect(tab) }
            )
        }
        Box(
            modifier = Modifier
                .padding(start = 2.dp)
                .size(44.dp)
                .clip(CircleShape)
                .background(c.surface.recess)
                .clickable(role = Role.Button, onClick = onOpenShelf)
                .semantics { contentDescription = "Open Quick Shelf" },
            contentAlignment = Alignment.Center
        ) {
            Icon(
                imageVector = UniSyncIcons.Expand,
                contentDescription = null,
                tint = c.text.secondary,
                modifier = Modifier.size(20.dp)
            )
            if (shelfBadge > 0) {
                Box(
                    modifier = Modifier
                        .align(Alignment.TopEnd)
                        .padding(2.dp)
                        .height(16.dp)
                        .widthIn(min = 16.dp)
                        .clip(CircleShape)
                        .background(c.accent.solid),
                    contentAlignment = Alignment.Center
                ) {
                    Text(
                        text = shelfBadge.toString(),
                        style = MaterialTheme.typography.labelSmall,
                        color = c.accent.onSolid,
                        maxLines = 1
                    )
                }
            }
        }
    }
}

@Composable
private fun DockItem(
    tab: DockTab,
    selected: Boolean,
    badge: Int,
    onClick: () -> Unit
) {
    val c = UniSyncTheme.colors
    val container by animateColorAsState(
        targetValue = if (selected) c.accent.subtle else c.surface.floating,
        animationSpec = tween(180),
        label = "dock-item-bg"
    )
    val content = if (selected) c.accent.fg else c.text.secondary
    // The active tab smoothly expands to show its label; inactive tabs collapse to icons.
    val labelWidth by animateDpAsState(
        targetValue = if (selected) 64.dp else 0.dp,
        animationSpec = tween(180),
        label = "dock-item-label"
    )
    Row(
        modifier = Modifier
            .heightIn(min = 48.dp)
            .widthIn(min = 48.dp)
            .clip(CircleShape)
            .background(container)
            .clickable(role = Role.Tab, onClick = onClick)
            .semantics { contentDescription = tab.label + if (selected) ", selected" else "" }
            .padding(horizontal = 12.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.Center
    ) {
        Icon(
            imageVector = if (selected) tab.selectedIcon else tab.unselectedIcon,
            contentDescription = null,
            tint = content,
            modifier = Modifier.size(22.dp)
        )
        if (labelWidth > 0.dp) {
            Row(modifier = Modifier.padding(start = 6.dp).widthIn(max = labelWidth)) {
                Text(
                    text = tab.label,
                    style = MaterialTheme.typography.labelLarge,
                    color = content,
                    maxLines = 1,
                    softWrap = false,
                    overflow = TextOverflow.Clip
                )
            }
        }
        if (badge > 0) {
            Box(
                modifier = Modifier
                    .padding(start = 4.dp)
                    .height(18.dp)
                    .widthIn(min = 18.dp)
                    .clip(CircleShape)
                    .background(c.accent.solid),
                contentAlignment = Alignment.Center
            ) {
                Text(
                    text = badge.toString(),
                    style = MaterialTheme.typography.labelSmall,
                    color = c.accent.onSolid,
                    maxLines = 1
                )
            }
        }
    }
}

/**
 * Drag-triggered Drop & Queue surface: while selected clips are dragged, the floating dock
 * morphs into paired personal devices plus the Paste Queue. Dropping on a device asks for
 * confirmation first (handled by the caller); the Paste Queue accepts drops directly.
 */
@Composable
fun DropTargetsDock(
    targets: List<DropTarget>,
    onDrop: (DropTarget) -> Unit,
    onDragSessionEnd: () -> Unit,
    modifier: Modifier = Modifier
) {
    val c = UniSyncTheme.colors
    var hoveredKey by remember { mutableStateOf<String?>(null) }
    Row(
        modifier = modifier
            .clip(RoundedCornerShape(28.dp))
            .background(c.surface.floating)
            .border(1.dp, c.accent.border, RoundedCornerShape(28.dp))
            .padding(horizontal = 8.dp, vertical = 6.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(4.dp)
    ) {
        targets.forEach { target ->
            val key = target.deviceId ?: "paste-queue"
            val hovered = hoveredKey == key
            val enabled = ClipDropLogic.acceptsDrop(target)
            val dropTarget = remember(target, enabled) {
                object : DragAndDropTarget {
                    override fun onEntered(event: DragAndDropEvent) {
                        if (enabled) hoveredKey = key
                    }

                    override fun onExited(event: DragAndDropEvent) {
                        if (hoveredKey == key) hoveredKey = null
                    }

                    override fun onDrop(event: DragAndDropEvent): Boolean {
                        hoveredKey = null
                        if (!enabled) return false
                        onDrop(target)
                        return true
                    }

                    override fun onEnded(event: DragAndDropEvent) {
                        hoveredKey = null
                        onDragSessionEnd()
                    }
                }
            }
            Row(
                modifier = Modifier
                    .heightIn(min = 48.dp)
                    .widthIn(min = 48.dp)
                    .dragAndDropTarget(
                        shouldStartDragAndDrop = { true },
                        target = dropTarget
                    )
                    .clip(CircleShape)
                    .background(
                        when {
                            hovered -> c.accent.subtleHover
                            enabled -> c.surface.recess
                            else -> c.surface.recess.copy(alpha = 0.5f)
                        }
                    )
                    .border(
                        1.dp,
                        if (hovered) c.accent.solid else c.border.subtle,
                        CircleShape
                    )
                    .semantics {
                        contentDescription = when (target.kind) {
                            DropTargetKind.DEVICE -> "Drop to send to ${target.label}"
                            DropTargetKind.PASTE_QUEUE -> "Drop to queue in Paste Queue"
                        }
                    }
                    .padding(horizontal = 12.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(6.dp)
            ) {
                Icon(
                    imageVector = when (target.kind) {
                        DropTargetKind.DEVICE -> UniSyncIcons.Circle
                        DropTargetKind.PASTE_QUEUE -> UniSyncIcons.Clipboard
                    },
                    contentDescription = null,
                    tint = when {
                        !enabled -> c.text.disabled
                        hovered -> c.accent.fg
                        else -> c.text.secondary
                    },
                    modifier = Modifier.size(20.dp)
                )
                Text(
                    text = target.label,
                    style = MaterialTheme.typography.labelLarge,
                    color = when {
                        !enabled -> c.text.disabled
                        hovered -> c.accent.fg
                        else -> c.text.primary
                    },
                    maxLines = 1,
                    softWrap = false,
                    overflow = TextOverflow.Ellipsis
                )
            }
        }
    }
}
