package org.unisync.android.ui.components

import androidx.compose.animation.animateColorAsState
import androidx.compose.animation.animateContentSize
import androidx.compose.animation.core.tween
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.detectVerticalDragGestures
import androidx.compose.foundation.gestures.scrollBy
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.absoluteOffset
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.layout.boundsInRoot
import androidx.compose.ui.layout.onGloballyPositioned
import androidx.compose.ui.layout.positionInRoot
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalLayoutDirection
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.IntOffset
import androidx.compose.ui.unit.LayoutDirection
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.delay
import org.unisync.android.ui.state.ClipDropLogic
import org.unisync.android.ui.state.ClipDropState
import org.unisync.android.ui.state.DropTarget
import org.unisync.android.ui.state.DropTargetKind
import org.unisync.android.ui.theme.UniSyncTheme
import kotlin.math.roundToInt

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
    val openShelf by rememberUpdatedState(onOpenShelf)
    Row(
        modifier = modifier
            .pointerInput(Unit) {
                var travel = 0f
                val threshold = 24.dp.toPx()
                detectVerticalDragGestures(
                    onDragStart = { travel = 0f },
                    onDragEnd = { if (travel <= -threshold) openShelf() }
                ) { change, dy ->
                    change.consume()
                    travel += dy
                }
            }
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
                modifier = if (tab == selected) Modifier.weight(1f, fill = false) else Modifier,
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
                imageVector = UniSyncIcons.ExpandUp,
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
    modifier: Modifier,
    onClick: () -> Unit
) {
    val c = UniSyncTheme.colors
    val container by animateColorAsState(
        targetValue = if (selected) c.accent.subtle else c.surface.floating,
        animationSpec = tween(180),
        label = "dock-item-bg"
    )
    val content = if (selected) c.accent.fg else c.text.secondary
    Row(
        modifier = modifier
            .animateContentSize(tween(180))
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
        if (selected) {
            Text(
                text = tab.label,
                modifier = Modifier.padding(start = 6.dp),
                style = MaterialTheme.typography.labelLarge,
                color = content,
                maxLines = 1,
                softWrap = false,
                overflow = TextOverflow.Ellipsis
            )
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
    dropState: ClipDropState,
    modifier: Modifier = Modifier
) {
    val c = UniSyncTheme.colors
    val scroll = rememberScrollState()
    val density = LocalDensity.current
    var viewport by remember { mutableStateOf(Rect.Zero) }
    val point = dropState.pointer
    val edge = with(density) { 28.dp.toPx() }
    val direction = when {
        point == null || !viewport.contains(point) -> 0
        point.x > viewport.right - edge -> 1
        point.x < viewport.left + edge -> -1
        else -> 0
    }
    // The drag belongs to the clip. Dwell at either edge to reach off-screen devices.
    val rtl = LocalLayoutDirection.current == LayoutDirection.Rtl
    LaunchedEffect(direction, rtl) {
        if (direction == 0) return@LaunchedEffect
        val step = with(density) { 6.dp.toPx() } * (if (rtl) -direction else direction)
        delay(180)
        while (scroll.scrollBy(step) != 0f) delay(16)
    }
    val hoveredTarget = dropState.hovered
    Row(
        modifier = modifier
            .clip(RoundedCornerShape(28.dp))
            .background(c.surface.floating)
            .border(1.dp, c.accent.border, RoundedCornerShape(28.dp))
            .onGloballyPositioned { viewport = it.boundsInRoot() }
            .horizontalScroll(scroll)
            .padding(horizontal = 8.dp, vertical = 6.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(4.dp)
    ) {
        targets.forEach { target ->
            val hovered = hoveredTarget == target
            val enabled = ClipDropLogic.acceptsDrop(target)
            DisposableEffect(dropState, target) {
                onDispose { dropState.unregister(target) }
            }
            Row(
                modifier = Modifier
                    .heightIn(min = 48.dp)
                    .widthIn(min = 48.dp, max = 200.dp)
                    .onGloballyPositioned { dropState.register(target, it.boundsInRoot()) }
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

@Composable
internal fun ClipDragGhost(dropState: ClipDropState) {
    val c = UniSyncTheme.colors
    val count = dropState.selectedIds.size
    var origin by remember { mutableStateOf<Offset?>(null) }
    Box(Modifier.onGloballyPositioned { origin = it.positionInRoot() }) {
        val measuredOrigin = origin ?: return@Box
        Text(
            text = if (count == 1) "1 clip" else "$count clips",
            style = MaterialTheme.typography.labelLarge,
            color = c.accent.onSolid,
            modifier = Modifier
                .absoluteOffset {
                    val point = (dropState.pointer ?: measuredOrigin) - measuredOrigin
                    IntOffset(point.x.roundToInt() - 32.dp.roundToPx(), point.y.roundToInt() - 64.dp.roundToPx())
                }
                .clip(CircleShape)
                .background(c.accent.solid)
                .padding(horizontal = 12.dp, vertical = 8.dp)
        )
    }
}
