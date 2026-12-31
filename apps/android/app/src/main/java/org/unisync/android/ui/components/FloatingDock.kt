package org.unisync.android.ui.components

import android.animation.ValueAnimator
import androidx.compose.animation.animateColorAsState
import androidx.compose.animation.core.tween
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.detectVerticalDragGestures
import androidx.compose.foundation.gestures.scrollBy
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.absoluteOffset
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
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
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Shape
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.layout.boundsInRoot
import androidx.compose.ui.layout.onGloballyPositioned
import androidx.compose.ui.layout.positionInRoot
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalLayoutDirection
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontWeight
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
            CODES -> UniSyncIcons.OtpKeyOutlined
            TRANSFERS -> UniSyncIcons.TransfersOutlined
            SETTINGS -> UniSyncIcons.SettingsOutlined
        }
}

/** Pure dock navigation rules, unit-tested without Compose. */
object DockNavigationLogic {
    const val RAIL_BREAKPOINT_DP = 600f
    const val DOCK_MAX_WIDTH_DP = 460f

    /** Dock order is fixed; the Teams junk-drawer tab is gone (its pages live in the Quick Shelf). */
    val orderedTabs: List<DockTab> = listOf(DockTab.CLIPS, DockTab.CODES, DockTab.TRANSFERS, DockTab.SETTINGS)

    /** Selecting the already-active dock tab scrolls that screen to the top instead of navigating. */
    fun isReselect(selected: DockTab, tapped: DockTab): Boolean = selected == tapped

    /** Switch to a start-edge floating rail on medium/expanded windows (landscape phones & tablets). */
    fun useNavigationRail(availableWidthDp: Float): Boolean = availableWidthDp >= RAIL_BREAKPOINT_DP

    /** Compact badge text for the More shelf handle. */
    fun badgeText(count: Int): String = if (count > 99) "99+" else count.toString()

    /** Equal-width slots when every label fits comfortably inside an even share >= 48 dp. */
    fun useEqualSlotWeights(labelWidths: List<Float>, itemPadding: Float, around: Float, available: Float): Boolean {
        if (labelWidths.isEmpty()) return false
        val slotWidth = (available - around) / labelWidths.size
        return slotWidth >= 48f && labelWidths.all { it + itemPadding <= slotWidth }
    }

    /** How far labels shrink so that every item, with More last, fits a narrow phone at large text. All sizes in dp. */
    fun labelScale(labelWidths: List<Float>, itemPadding: Float, around: Float, available: Float): Float =
        generateSequence(1f) { it - 0.05f }.first { scale ->
            scale <= 0.5f ||
                around + labelWidths.sumOf { maxOf(48f, it * scale + itemPadding).toDouble() } <= available
        }

    /** Safety-net horizontal scroll only when even scaled minimum 48 dp targets exceed extreme widths. */
    fun needsHorizontalScroll(
        labelWidths: List<Float>,
        labelScale: Float,
        itemPadding: Float,
        around: Float,
        available: Float
    ): Boolean = around + labelWidths.sumOf { maxOf(48f, it * labelScale + itemPadding).toDouble() } > available + 0.5
}

/** Shared elevated floating capsule used by navigation, selection actions, and drag drop targets. */
@Composable
internal fun FloatingDockSurface(
    borderColor: Color,
    modifier: Modifier = Modifier,
    shape: Shape = CircleShape,
    content: @Composable () -> Unit
) {
    val c = UniSyncTheme.colors
    Surface(
        modifier = modifier,
        shape = shape,
        color = Color.Transparent,
        contentColor = c.text.primary,
        tonalElevation = 0.dp,
        shadowElevation = 4.dp,
        border = BorderStroke(
            1.dp,
            Brush.verticalGradient(listOf(borderColor, c.border.subtle, c.border.default))
        )
    ) {
        Box {
            DockGlass()
            content()
        }
    }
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
    val labels = remember { DockNavigationLogic.orderedTabs.map { it.label } + "More" }
    FloatingDockRow(labels, modifier, onOpenShelf) { slotModifier, labelPadding, labelStyle, itemShape, showDivider ->
        DockNavigationLogic.orderedTabs.forEach { tab ->
            DockItem(
                tab = tab,
                selected = tab == selected,
                labelPadding = labelPadding,
                labelStyle = labelStyle,
                shape = itemShape,
                modifier = slotModifier,
                onClick = { onSelect(tab) }
            )
        }
        if (showDivider) {
            Box(
                modifier = Modifier
                    .width(1.dp)
                    .height(24.dp)
                    .background(c.border.subtle)
            )
        }
        MoreDockItem(
            shelfBadge = shelfBadge,
            labelPadding = labelPadding,
            labelStyle = labelStyle,
            shape = itemShape,
            modifier = slotModifier,
            onOpenShelf = onOpenShelf
        )
    }
}

@Composable
internal fun FloatingDockRow(
    labels: List<String>,
    modifier: Modifier,
    onOpenShelf: (() -> Unit)?,
    content: @Composable (Modifier, Dp, TextStyle, Shape, Boolean) -> Unit
) = BoxWithConstraints(modifier.fillMaxWidth(), contentAlignment = Alignment.Center) {
    val c = UniSyncTheme.colors
    val density = LocalDensity.current
    val navigation = onOpenShelf != null
    val width = minOf(maxWidth, DockNavigationLogic.DOCK_MAX_WIDTH_DP.dp)
    val largeText = density.fontScale >= 1.5f
    val narrow = width < 340.dp
    val labelPadding = when {
        largeText -> 2.dp
        narrow -> 4.dp
        else -> 6.dp
    }
    val edge = if (largeText || narrow) 6.dp else 8.dp
    val gap = if (largeText || narrow) 2.dp else 4.dp
    val divider = navigation && !largeText && !narrow
    val shape = if (largeText) RoundedCornerShape(18.dp) else CircleShape
    val style = MaterialTheme.typography.labelMedium
    val measurer = rememberTextMeasurer()
    val widths = remember(density, style, labels) {
        labels.map { with(density) { measurer.measure(it, style.copy(fontWeight = FontWeight.SemiBold)).size.width.toDp().value + 1f } }
    }
    val around = (edge * 2 + gap * (labels.size - 1) + (if (divider) 1.dp + gap else 0.dp) + 2.dp).value
    val padding = labelPadding.value * 2
    val equalSlots = DockNavigationLogic.useEqualSlotWeights(widths, padding, around, width.value)
    val scale = DockNavigationLogic.labelScale(widths, padding, around, width.value)
    val scroll = DockNavigationLogic.needsHorizontalScroll(widths, scale, padding, around, width.value)
    val labelStyle = style.copy(fontSize = style.fontSize * scale, lineHeight = style.lineHeight * scale)
    val openShelf by rememberUpdatedState(onOpenShelf)
    val gestures = if (!navigation) Modifier else Modifier.selectableGroup().pointerInput(Unit) {
        var travel = 0f
        val threshold = 24.dp.toPx()
        detectVerticalDragGestures(
            onDragStart = { travel = 0f },
            onDragEnd = { if (travel <= -threshold) openShelf?.invoke() }
        ) { change, dy ->
            change.consume()
            travel += dy
        }
    }
    FloatingDockSurface(
        borderColor = if (navigation) c.border.strong else c.accent.border,
        modifier = Modifier.width(width).testTag(if (navigation) "floating-nav-dock" else "selection-action-dock")
    ) {
        Row(
            modifier = gestures
                .then(if (scroll) Modifier.horizontalScroll(rememberScrollState()) else Modifier.fillMaxWidth())
                .padding(horizontal = edge, vertical = 5.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = if (equalSlots || scroll) Arrangement.spacedBy(gap, Alignment.CenterHorizontally)
                else Arrangement.SpaceBetween
        ) {
            val slot = if (equalSlots && !scroll) Modifier.weight(1f) else Modifier
            content(slot, labelPadding, labelStyle, shape, divider)
        }
    }
}

/**
 * Start-edge floating navigation rail for landscape phones and tablets (>= 600 dp wide).
 * Reclaims vertical height while preserving the exact same destinations, tokens, and 48 dp targets.
 */
@Composable
fun FloatingNavRail(
    selected: DockTab?,
    onSelect: (DockTab) -> Unit,
    onOpenShelf: () -> Unit,
    modifier: Modifier = Modifier,
    shelfBadge: Int = 0
) {
    val c = UniSyncTheme.colors
    val largeText = LocalDensity.current.fontScale >= 1.5f
    val itemShape = if (largeText) RoundedCornerShape(14.dp) else RoundedCornerShape(20.dp)
    val labelStyle = MaterialTheme.typography.labelMedium
    FloatingDockSurface(
        borderColor = c.border.strong,
        shape = RoundedCornerShape(28.dp),
        modifier = modifier.testTag("floating-nav-rail")
    ) {
        Column(
            modifier = Modifier
                .verticalScroll(rememberScrollState())
                .selectableGroup()
                .padding(horizontal = 6.dp, vertical = 8.dp),
            horizontalAlignment = Alignment.CenterHorizontally,
            verticalArrangement = Arrangement.spacedBy(4.dp)
        ) {
            DockNavigationLogic.orderedTabs.forEach { tab ->
                DockItem(
                    tab = tab,
                    selected = tab == selected,
                    labelPadding = 8.dp,
                    labelStyle = labelStyle,
                    shape = itemShape,
                    minWidth = 64.dp,
                    onClick = { onSelect(tab) }
                )
            }
            Box(
                modifier = Modifier
                    .padding(vertical = 2.dp)
                    .width(32.dp)
                    .height(1.dp)
                    .background(c.border.subtle)
            )
            MoreDockItem(
                shelfBadge = shelfBadge,
                labelPadding = 8.dp,
                labelStyle = labelStyle,
                shape = itemShape,
                minWidth = 64.dp,
                onOpenShelf = onOpenShelf
            )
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
    modifier: Modifier = Modifier,
    minWidth: Dp = 48.dp,
    onClick: () -> Unit
) {
    val c = UniSyncTheme.colors
    val container by animateColorAsState(
        targetValue = if (selected) c.accent.solid.copy(alpha = if (c.isDark) 0.21f else 0.13f) else Color.Transparent,
        animationSpec = tween(if (ValueAnimator.areAnimatorsEnabled()) 180 else 0),
        label = "dock-item-bg"
    )
    val content = if (selected) c.accent.fg else c.text.secondary
    Column(
        modifier = modifier
            .heightIn(min = 52.dp)
            .widthIn(min = minWidth)
            .clip(shape)
            .background(container)
            .then(if (selected) Modifier.border(1.dp, c.accent.solid.copy(alpha = 0.24f), shape) else Modifier)
            .selectable(selected = selected, role = Role.Tab, onClick = onClick)
            .padding(horizontal = labelPadding, vertical = 6.dp),
        horizontalAlignment = Alignment.CenterHorizontally,
        verticalArrangement = Arrangement.spacedBy(2.dp, Alignment.CenterVertically)
    ) {
        Icon(
            imageVector = if (selected) tab.selectedIcon else tab.unselectedIcon,
            contentDescription = null,
            tint = content,
            modifier = Modifier.size(22.dp)
        )
        Text(
            text = tab.label,
            style = labelStyle,
            fontWeight = if (selected) FontWeight.SemiBold else FontWeight.Medium,
            color = content,
            maxLines = 1,
            softWrap = false,
            overflow = TextOverflow.Ellipsis
        )
    }
}

@Composable
private fun MoreDockItem(
    shelfBadge: Int,
    labelPadding: Dp,
    labelStyle: TextStyle,
    shape: Shape,
    modifier: Modifier = Modifier,
    minWidth: Dp = 48.dp,
    onOpenShelf: () -> Unit
) {
    val c = UniSyncTheme.colors
    Column(
        modifier = modifier
            .widthIn(min = minWidth)
            .heightIn(min = 52.dp)
            .clip(shape)
            .clickable(role = Role.Button, onClick = onOpenShelf)
            .semantics {
                if (shelfBadge > 0) stateDescription = "$shelfBadge waiting"
            }
            .padding(horizontal = labelPadding, vertical = 6.dp),
        horizontalAlignment = Alignment.CenterHorizontally,
        verticalArrangement = Arrangement.spacedBy(2.dp, Alignment.CenterVertically)
    ) {
        Box(
            modifier = Modifier.heightIn(min = 22.dp),
            contentAlignment = Alignment.Center
        ) {
            Icon(
                imageVector = UniSyncIcons.More,
                contentDescription = null,
                tint = c.text.secondary,
                modifier = Modifier.size(22.dp)
            )
            if (shelfBadge > 0) {
                Text(
                    text = DockNavigationLogic.badgeText(shelfBadge),
                    style = labelStyle.copy(fontWeight = FontWeight.SemiBold),
                    color = c.accent.onSolid,
                    maxLines = 1,
                    softWrap = false,
                    modifier = Modifier
                        .align(Alignment.TopEnd)
                        .padding(start = 14.dp)
                        .clip(CircleShape)
                        .background(c.accent.solid)
                        .padding(horizontal = 4.dp, vertical = 1.dp)
                        .clearAndSetSemantics {}
                )
            }
        }
        Text(
            text = "More",
            style = labelStyle,
            fontWeight = FontWeight.Medium,
            color = c.text.secondary,
            maxLines = 1,
            softWrap = false,
            overflow = TextOverflow.Ellipsis
        )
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
    FloatingDockSurface(
        borderColor = c.accent.border,
        modifier = modifier.testTag("drop-targets-dock")
    ) {
        Row(
            modifier = Modifier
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
