package org.unisync.android.ui.components

import android.animation.ValueAnimator
import androidx.compose.animation.animateColorAsState
import androidx.compose.animation.core.tween
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.foundation.gestures.detectVerticalDragGestures
import androidx.compose.foundation.gestures.scrollBy
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.absoluteOffset
import androidx.compose.foundation.layout.Row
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
import androidx.compose.ui.graphics.Shape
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
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.rememberTextMeasurer
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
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
 * Four labeled destinations and a More menu for the remaining workspace tools.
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

    /** How far labels shrink so that every item, with More last, fits a narrow phone at large text. All sizes in dp. */
    fun labelScale(labelWidths: List<Float>, itemPadding: Float, around: Float, available: Float): Float =
        generateSequence(1f) { it - 0.05f }.first { scale ->
            scale <= 0.5f ||
                around + labelWidths.sumOf { maxOf(48f, it * scale + itemPadding).toDouble() } <= available
        }
}

@Composable
fun FloatingDock(
    selected: DockTab?,
    onSelect: (DockTab) -> Unit,
    onOpenShelf: () -> Unit,
    modifier: Modifier = Modifier,
    shelfBadge: Int = 0
) = BoxWithConstraints(modifier) {
    val c = UniSyncTheme.colors
    val density = LocalDensity.current
    val largeText = density.fontScale >= 1.5f
    val labelPadding = if (largeText) 1.dp else 6.dp
    val edgePadding = if (largeText) 4.dp else 8.dp
    val gap = if (largeText) 2.dp else 4.dp
    val itemShape = if (largeText) RoundedCornerShape(12.dp) else CircleShape
    val baseStyle = MaterialTheme.typography.labelSmall
    val measurer = rememberTextMeasurer()
    val labelScale = remember(maxWidth, density, baseStyle) {
        val labels = DockNavigationLogic.orderedTabs.map { it.label } + "More"
        DockNavigationLogic.labelScale(
            labelWidths = labels.map { with(density) { measurer.measure(it, baseStyle).size.width.toDp().value } },
            itemPadding = labelPadding.value * 2,
            around = edgePadding.value * 2 + gap.value * (labels.size - 1),
            available = maxWidth.value
        )
    }
    val labelStyle = baseStyle.copy(
        fontSize = baseStyle.fontSize * labelScale,
        lineHeight = baseStyle.lineHeight * labelScale
    )
    val openShelf by rememberUpdatedState(onOpenShelf)
    Row(
        modifier = Modifier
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
            .horizontalScroll(rememberScrollState())
            .selectableGroup()
            .padding(horizontal = edgePadding, vertical = 6.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(gap)
    ) {
        DockNavigationLogic.orderedTabs.forEach { tab ->
            DockItem(
                tab = tab,
                selected = tab == selected,
                labelPadding = labelPadding,
                labelStyle = labelStyle,
                shape = itemShape,
                onClick = { onSelect(tab) }
            )
        }
        Column(
            modifier = Modifier
                .widthIn(min = 48.dp)
                .heightIn(min = 48.dp)
                .clip(itemShape)
                .background(c.surface.recess)
                .clickable(role = Role.Button, onClick = onOpenShelf)
                .padding(horizontal = labelPadding, vertical = 4.dp),
            horizontalAlignment = Alignment.CenterHorizontally,
            verticalArrangement = Arrangement.Center
        ) {
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(4.dp)) {
                Icon(
                    imageVector = UniSyncIcons.More,
                    contentDescription = null,
                    tint = c.text.secondary,
                    modifier = Modifier.size(20.dp)
                )
                if (shelfBadge > 0) {
                    Text(
                        text = shelfBadge.toString(),
                        style = MaterialTheme.typography.labelSmall,
                        color = c.accent.onSolid,
                        modifier = Modifier.clip(CircleShape).background(c.accent.solid)
                            .padding(horizontal = 5.dp, vertical = 2.dp)
                            .semantics { contentDescription = "$shelfBadge waiting" }
                    )
                }
            }
            Text("More", style = labelStyle, color = c.text.secondary)
        }
    }
}

@Composable
private fun DockItem(
    tab: DockTab,
    selected: Boolean,
    labelPadding: Dp,
    labelStyle: TextStyle,
    shape: Shape,
    onClick: () -> Unit
) {
    val c = UniSyncTheme.colors
    val container by animateColorAsState(
        targetValue = if (selected) c.accent.subtle else c.surface.floating,
        animationSpec = tween(if (ValueAnimator.areAnimatorsEnabled()) 180 else 0),
        label = "dock-item-bg"
    )
    val content = if (selected) c.accent.fg else c.text.secondary
    Column(
        modifier = Modifier
            .heightIn(min = 48.dp)
            .widthIn(min = 48.dp)
            .clip(shape)
            .background(container)
            .then(if (selected) Modifier.border(1.dp, c.accent.border, shape) else Modifier)
            .selectable(selected = selected, role = Role.Tab, onClick = onClick)
            .padding(horizontal = labelPadding, vertical = 4.dp),
        horizontalAlignment = Alignment.CenterHorizontally,
        verticalArrangement = Arrangement.Center
    ) {
        Icon(
            imageVector = if (selected) tab.selectedIcon else tab.unselectedIcon,
            contentDescription = null,
            tint = content,
            modifier = Modifier.size(20.dp)
        )
        Text(tab.label, style = labelStyle, color = content)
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
