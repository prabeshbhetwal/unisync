package org.unisync.android.ui.components

import android.animation.ValueAnimator
import androidx.compose.animation.core.Animatable
import androidx.compose.animation.core.LinearEasing
import androidx.compose.animation.core.RepeatMode
import androidx.compose.animation.core.animateFloat
import androidx.compose.animation.core.infiniteRepeatable
import androidx.compose.animation.core.rememberInfiniteTransition
import androidx.compose.animation.core.spring
import androidx.compose.animation.core.tween
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.sizeIn
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.BottomSheetDefaults
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Text
import androidx.compose.material3.minimumInteractiveComponentSize
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.rotate
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.PathEffect
import androidx.compose.ui.graphics.Shape
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.StrokeJoin
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import org.unisync.android.nativebridge.DeliveryReceiptState
import org.unisync.android.nativebridge.PeerDeliveryEntry
import org.unisync.android.nativebridge.PeerDeliveryStatus
import org.unisync.android.nativebridge.PeerInfo
import org.unisync.android.ui.state.E2eeChipModel
import org.unisync.android.ui.state.E2eeState
import org.unisync.android.ui.state.TransportTier
import org.unisync.android.ui.state.platformLabel
import org.unisync.android.ui.theme.ChipTone
import org.unisync.android.ui.theme.UniSyncCaption
import org.unisync.android.ui.theme.UniSyncMicro
import org.unisync.android.ui.theme.UniSyncMicroName
import org.unisync.android.ui.theme.UniSyncSpacing
import org.unisync.android.ui.theme.UniSyncTheme
import java.util.Locale

@OptIn(ExperimentalFoundationApi::class)
/** Card surface: `raised` + 1 dp `border.subtle`, radius 12 (DESIGN.md §6/§7). */
@Composable
fun UniSyncCard(
    modifier: Modifier = Modifier,
    shape: Shape = RoundedCornerShape(12.dp),
    containerColor: Color = UniSyncTheme.colors.surface.raised,
    borderColor: Color = UniSyncTheme.colors.border.subtle,
    contentPadding: PaddingValues = PaddingValues(UniSyncSpacing.cardPadding),
    onClick: (() -> Unit)? = null,
    onLongClick: (() -> Unit)? = null,
    content: @Composable ColumnScope.() -> Unit
) {
    val base = modifier
        .clip(shape)
        .background(containerColor)
        .border(BorderStroke(1.dp, borderColor), shape)
    val interactive = if (onClick != null) {
        base.combinedClickable(role = Role.Button, onClick = onClick, onLongClick = onLongClick)
    } else {
        base
    }
    Column(modifier = interactive.padding(contentPadding), content = content)
}

/** Lets TalkBack jump between page titles and sections. */
fun Modifier.asHeading(): Modifier = semantics { heading() }

/** TalkBack reads this text out when it appears or changes. Not for text that changes every second. */
fun Modifier.announced(): Modifier = semantics { liveRegion = LiveRegionMode.Polite }

/** `micro` section label (`PINNED`, `TODAY`, …) in `text.tertiary`. */
@Composable
fun SectionLabel(text: String, modifier: Modifier = Modifier) {
    Text(
        text = text,
        style = UniSyncMicroName,
        color = UniSyncTheme.colors.text.tertiary,
        modifier = modifier.asHeading().padding(horizontal = 4.dp, vertical = 4.dp)
    )
}

enum class PillStyle { NEUTRAL, ACCENT, SUCCESS, INFO, WARNING, DANGER }

@Composable
private fun pillTone(style: PillStyle): ChipTone {
    val c = UniSyncTheme.colors
    return when (style) {
        PillStyle.NEUTRAL -> ChipTone(c.text.secondary, c.surface.overlay, c.border.subtle)
        PillStyle.ACCENT -> ChipTone(c.accent.fg, c.accent.subtle, c.accent.border)
        PillStyle.SUCCESS -> c.e2ee.online
        PillStyle.INFO -> c.e2ee.syncing
        PillStyle.WARNING -> c.e2ee.attention
        PillStyle.DANGER -> ChipTone(c.status.danger.fg, c.surface.overlay, c.status.danger.fg.copy(alpha = 0.4f))
    }
}

/** Pill: min height 20 dp (expands at 200% font scale), radius full, `micro` text, optional 12 dp glyph. */
@Composable
fun UniSyncPill(
    text: String,
    modifier: Modifier = Modifier,
    style: PillStyle = PillStyle.NEUTRAL,
    icon: ImageVector? = null,
    uppercase: Boolean = false
) {
    val tone = pillTone(style)
    Row(
        modifier = modifier
            .heightIn(min = 20.dp)
            .clip(CircleShape)
            .background(tone.bg)
            .border(1.dp, tone.border, CircleShape)
            .padding(horizontal = 6.dp, vertical = 2.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(3.dp)
    ) {
        if (icon != null) {
            Icon(icon, contentDescription = null, tint = tone.fg, modifier = Modifier.size(12.dp))
        }
        Text(
            text = if (uppercase) text.uppercase(Locale.ROOT) else text,
            style = UniSyncMicro,
            color = tone.fg,
            maxLines = 1,
            overflow = TextOverflow.Ellipsis
        )
    }
}

@Composable
fun transportColor(tier: TransportTier): Color {
    val c = UniSyncTheme.colors
    return when (tier) {
        TransportTier.LAN, TransportTier.MESH, TransportTier.P2P, TransportTier.RELAY -> c.status.success.fg
        TransportTier.SEEN_LAN -> c.accent.fg
        TransportTier.OFFLINE -> c.transport.offline
    }
}

/** Connection status badge: 6 dp dot + `micro` label on `surface.overlay`, min height 18 dp, radius full. */
@Composable
fun TransportBadge(tier: TransportTier, modifier: Modifier = Modifier) {
    val color = transportColor(tier)
    Row(
        modifier = modifier
            .heightIn(min = 18.dp)
            .clip(CircleShape)
            .background(UniSyncTheme.colors.surface.overlay)
            .padding(horizontal = 7.dp, vertical = 2.dp)
            .semantics { contentDescription = "Status: ${tier.statusLabel}" },
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(5.dp)
    ) {
        Box(
            Modifier
                .size(6.dp)
                .clip(CircleShape)
                .background(color)
        )
        Text(
            text = tier.statusLabel.replaceFirstChar { it.uppercase() },
            modifier = Modifier.clearAndSetSemantics {},
            style = UniSyncMicroName,
            color = color
        )
    }
}

/**
 * Persistent E2EE status chip in the top bar (DESIGN.md §3.5 & §14.3):
 * full 48 dp clickable hit target on the outer box, polite TalkBack live region,
 * and reduced-motion guard via `ValueAnimator.areAnimatorsEnabled()`.
 */
@Composable
fun E2eeStatusChip(model: E2eeChipModel, onClick: () -> Unit, modifier: Modifier = Modifier) {
    val c = UniSyncTheme.colors.e2ee
    val tone = when (model.state) {
        E2eeState.LOCAL_ONLY, E2eeState.IDLE -> c.localOnly
        E2eeState.ONLINE -> c.online
        E2eeState.SYNCING, E2eeState.VIA_RELAY -> c.syncing
    }
    val icon = when (model.state) {
        E2eeState.LOCAL_ONLY -> UniSyncIcons.LocalOnly
        E2eeState.ONLINE -> UniSyncIcons.E2eeOnline
        E2eeState.SYNCING -> UniSyncIcons.Syncing
        E2eeState.IDLE -> UniSyncIcons.ShieldIdle
        E2eeState.VIA_RELAY -> UniSyncIcons.CloudLock
    }
    val animatorsEnabled = ValueAnimator.areAnimatorsEnabled()
    val spin = if (model.state == E2eeState.SYNCING && animatorsEnabled) {
        val t = rememberInfiniteTransition(label = "e2ee-spin")
        val angle by t.animateFloat(
            initialValue = 0f,
            targetValue = 360f,
            animationSpec = infiniteRepeatable(tween(1200, easing = LinearEasing), RepeatMode.Restart),
            label = "e2ee-angle"
        )
        angle
    } else {
        0f
    }
    Box(
        modifier = modifier
            .minimumInteractiveComponentSize()
            .sizeIn(minWidth = 48.dp, minHeight = 48.dp)
            .clip(CircleShape)
            .clickable(role = Role.Button, onClick = onClick)
            .semantics(mergeDescendants = true) {
                contentDescription = model.description
                liveRegion = LiveRegionMode.Polite
            },
        contentAlignment = Alignment.Center
    ) {
        Row(
            modifier = Modifier
                .heightIn(min = 32.dp)
                .clip(CircleShape)
                .background(tone.bg)
                .border(1.dp, tone.border, CircleShape)
                .padding(horizontal = 10.dp, vertical = 6.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(6.dp)
        ) {
            Icon(
                icon,
                contentDescription = null,
                tint = tone.fg,
                modifier = Modifier
                    .size(14.dp)
                    .rotate(spin)
            )
            Text(
                text = model.label,
                modifier = Modifier.clearAndSetSemantics {},
                style = MaterialTheme.typography.labelSmall,
                color = tone.fg
            )
        }
    }
}

/** 40 dp leading glyph in an `overlay` circle (Capture Hub / settings rows). */
@Composable
fun GlyphCircle(
    icon: ImageVector,
    modifier: Modifier = Modifier,
    tint: Color = UniSyncTheme.colors.text.secondary,
    size: Dp = 40.dp
) {
    Box(
        modifier = modifier
            .size(size)
            .clip(CircleShape)
            .background(UniSyncTheme.colors.surface.overlay),
        contentAlignment = Alignment.Center
    ) {
        Icon(icon, contentDescription = null, tint = tint, modifier = Modifier.size(size / 2))
    }
}

/** Small wrapper so every icon button meets the 48 dp Android hit target. */
@Composable
fun UniSyncIconButton(
    icon: ImageVector,
    contentDescription: String,
    onClick: () -> Unit,
    modifier: Modifier = Modifier,
    tint: Color = UniSyncTheme.colors.text.secondary,
    iconSize: Dp = 22.dp,
    enabled: Boolean = true
) {
    Box(
        modifier = modifier
            .minimumInteractiveComponentSize()
            .size(UniSyncSpacing.hitTarget)
            .clip(CircleShape)
            .clickable(enabled = enabled, role = Role.Button, onClick = onClick),
        contentAlignment = Alignment.Center
    ) {
        Icon(icon, contentDescription = contentDescription, tint = tint, modifier = Modifier.size(iconSize))
    }
}

/**
 * Segmented control (System / Dark / Light, Add-device mode, …):
 * track `surface.overlay`, selected segment `accent.subtle` / `accent.fg`, >= 48 dp hit targets.
 */
@Composable
fun <T> SegmentedControl(
    options: List<T>,
    selected: T,
    label: (T) -> String,
    onSelect: (T) -> Unit,
    modifier: Modifier = Modifier,
    icon: ((T) -> ImageVector)? = null
) {
    val c = UniSyncTheme.colors
    Row(
        modifier = modifier
            .clip(RoundedCornerShape(12.dp))
            .background(c.surface.overlay)
            .border(1.dp, c.border.default, RoundedCornerShape(12.dp))
            .padding(3.dp)
            .selectableGroup(),
        horizontalArrangement = Arrangement.spacedBy(3.dp)
    ) {
        options.forEach { option ->
            val isSelected = option == selected
            Row(
                modifier = Modifier
                    .weight(1f)
                    .heightIn(min = 48.dp)
                    .clip(RoundedCornerShape(9.dp))
                    .background(if (isSelected) c.accent.subtle else Color.Transparent)
                    .border(
                        1.dp,
                        if (isSelected) c.accent.border else Color.Transparent,
                        RoundedCornerShape(9.dp)
                    )
                    .selectable(selected = isSelected, role = Role.RadioButton) { onSelect(option) }
                    .padding(horizontal = 8.dp, vertical = 6.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.Center
            ) {
                val fg = if (isSelected) c.accent.fg else c.text.secondary
                if (icon != null && LocalDensity.current.fontScale <= 1.3f) {
                    Icon(icon(option), contentDescription = null, tint = fg, modifier = Modifier.size(16.dp))
                    Spacer(Modifier.width(6.dp))
                }
                Text(
                    text = label(option),
                    style = MaterialTheme.typography.labelLarge,
                    color = fg,
                    textAlign = TextAlign.Center
                )
            }
        }
    }
}

/** Accessibility & summary copy for [DeliveryReceiptState]. */
fun deliveryReceiptSummary(state: DeliveryReceiptState): String = when (state) {
    is DeliveryReceiptState.Local -> "Saved locally on this device"
    is DeliveryReceiptState.Online -> "Confirmed on ${state.acked} of ${state.total} eligible devices"
    is DeliveryReceiptState.SizeLimit -> "Attachment available on demand"
    is DeliveryReceiptState.AllDevices -> "Confirmed on all ${state.total} eligible devices"
}

/** Compact pill label for [DeliveryReceiptState]. */
fun deliveryReceiptPillLabel(state: DeliveryReceiptState): String = when (state) {
    is DeliveryReceiptState.Local -> "Local only"
    is DeliveryReceiptState.Online -> "${state.acked} of ${state.total}"
    is DeliveryReceiptState.SizeLimit -> "On demand"
    is DeliveryReceiptState.AllDevices -> "All ${state.total} devices"
}

/**
 * 12 dp translucent whisper-glass circular delivery receipt badge (DESIGN.md §3.2b).
 * Uses exclusively `UniSyncTheme.colors.receipt.{local,online,limit,all}` and wraps interactive
 * badges in a 48 dp accessible touch target.
 */
@Composable
fun DeliveryReceiptBadge(
    state: DeliveryReceiptState,
    modifier: Modifier = Modifier,
    onClick: (() -> Unit)? = null
) {
    val receiptColors = UniSyncTheme.colors.receipt
    val tone = when (state) {
        is DeliveryReceiptState.Local -> receiptColors.local
        is DeliveryReceiptState.Online -> receiptColors.online
        is DeliveryReceiptState.SizeLimit -> receiptColors.limit
        is DeliveryReceiptState.AllDevices -> receiptColors.all
    }
    val animatorsEnabled = ValueAnimator.areAnimatorsEnabled()
    val scale = remember { Animatable(1f) }
    var previousState by remember { mutableStateOf<DeliveryReceiptState?>(null) }

    LaunchedEffect(state) {
        val promoted = previousState != null &&
            previousState !is DeliveryReceiptState.AllDevices &&
            state is DeliveryReceiptState.AllDevices
        previousState = state
        if (promoted && animatorsEnabled) {
            scale.snapTo(0.84f)
            scale.animateTo(
                targetValue = 1f,
                animationSpec = spring(dampingRatio = 0.55f, stiffness = 500f)
            )
        } else {
            scale.snapTo(1f)
        }
    }

    val summary = deliveryReceiptSummary(state)
    val containerModifier = if (onClick != null) {
        modifier
            .minimumInteractiveComponentSize()
            .sizeIn(minWidth = UniSyncSpacing.hitTarget, minHeight = UniSyncSpacing.hitTarget)
            .clip(CircleShape)
            .clickable(role = Role.Button, onClick = onClick)
            .semantics(mergeDescendants = true) {
                contentDescription = "$summary. Tap for delivery details."
            }
    } else {
        modifier
            .size(16.dp)
            .semantics(mergeDescendants = true) {
                contentDescription = summary
            }
    }

    Box(modifier = containerModifier, contentAlignment = Alignment.Center) {
        Canvas(
            modifier = Modifier
                .size(12.dp)
                .graphicsLayer {
                    scaleX = scale.value
                    scaleY = scale.value
                }
        ) {
            val ringWidth = 1.dp.toPx()
            val radius = (size.minDimension - ringWidth) / 2f
            val w = size.width
            val h = size.height
            val glyphStroke = Stroke(
                width = 1.15.dp.toPx(),
                cap = StrokeCap.Round,
                join = StrokeJoin.Round
            )

            if (state is DeliveryReceiptState.AllDevices || state is DeliveryReceiptState.SizeLimit) {
                drawCircle(color = tone.bg, radius = radius)
            }

            val ringStyle = if (state is DeliveryReceiptState.SizeLimit) {
                Stroke(
                    width = ringWidth,
                    pathEffect = PathEffect.dashPathEffect(
                        floatArrayOf(2.1.dp.toPx(), 1.6.dp.toPx()),
                        0f
                    )
                )
            } else {
                Stroke(width = ringWidth)
            }
            drawCircle(color = tone.ring, radius = radius, style = ringStyle)

            when (state) {
                is DeliveryReceiptState.Local -> {
                    val check = Path().apply {
                        moveTo(w * 0.27f, h * 0.53f)
                        lineTo(w * 0.44f, h * 0.70f)
                        lineTo(w * 0.74f, h * 0.34f)
                    }
                    drawPath(path = check, color = tone.ink, style = glyphStroke)
                }

                is DeliveryReceiptState.Online, is DeliveryReceiptState.AllDevices -> {
                    val first = Path().apply {
                        moveTo(w * 0.16f, h * 0.54f)
                        lineTo(w * 0.33f, h * 0.70f)
                        lineTo(w * 0.61f, h * 0.34f)
                    }
                    val second = Path().apply {
                        moveTo(w * 0.42f, h * 0.54f)
                        lineTo(w * 0.59f, h * 0.70f)
                        lineTo(w * 0.86f, h * 0.34f)
                    }
                    drawPath(path = first, color = tone.ink, style = glyphStroke)
                    drawPath(path = second, color = tone.ink, style = glyphStroke)
                }

                is DeliveryReceiptState.SizeLimit -> {
                    drawLine(
                        color = tone.ink,
                        start = Offset(w * 0.5f, h * 0.24f),
                        end = Offset(w * 0.5f, h * 0.74f),
                        strokeWidth = 1.15.dp.toPx(),
                        cap = StrokeCap.Round
                    )
                    val head = Path().apply {
                        moveTo(w * 0.31f, h * 0.56f)
                        lineTo(w * 0.5f, h * 0.75f)
                        lineTo(w * 0.69f, h * 0.56f)
                    }
                    drawPath(path = head, color = tone.ink, style = glyphStroke)
                }
            }
        }
    }
}

/** Platform icon helper for device avatars across Circle, Peer Filter Strip, and File Transfers. */
fun peerPlatformIcon(platform: String): ImageVector {
    val label = platformLabel(platform)
    return if (label == "Android" || label == "iOS") UniSyncIcons.Phone else UniSyncIcons.Computer
}

/** Circular device avatar with a 5 dp live status dot and optional accent selection ring. */
@Composable
fun PeerAvatarCircle(
    icon: ImageVector,
    selected: Boolean,
    online: Boolean,
    modifier: Modifier = Modifier,
    nearby: Boolean = false,
    showDot: Boolean = true,
    avatarSize: Dp = 36.dp,
    dotSize: Dp = 5.dp,
    cutoutColor: Color = UniSyncTheme.colors.surface.canvas
) {
    val c = UniSyncTheme.colors
    val dotColor = when {
        online -> c.status.success.fg
        nearby -> c.accent.fg
        else -> c.transport.offline
    }
    Box(modifier = modifier.size(avatarSize), contentAlignment = Alignment.Center) {
        Box(
            modifier = Modifier
                .size(avatarSize)
                .clip(CircleShape)
                .background(if (selected) c.accent.subtle else c.surface.overlay)
                .border(
                    width = if (selected) 1.5.dp else 1.dp,
                    color = if (selected) c.accent.border else c.border.subtle,
                    shape = CircleShape
                ),
            contentAlignment = Alignment.Center
        ) {
            Icon(
                imageVector = icon,
                contentDescription = null,
                tint = if (selected) c.accent.fg else c.text.secondary,
                modifier = Modifier.size(avatarSize * 0.48f)
            )
        }
        if (showDot) {
            Box(
                modifier = Modifier
                    .align(Alignment.BottomEnd)
                    .size(dotSize + 2.dp)
                    .clip(CircleShape)
                    .background(cutoutColor),
                contentAlignment = Alignment.Center
            ) {
                Box(
                    modifier = Modifier
                        .size(dotSize)
                        .clip(CircleShape)
                        .background(dotColor)
                )
            }
        }
    }
}

/**
 * Quiet horizontal circular peer target filter strip (`All` + paired devices with 5 dp live dots)
 * rendered at the top of the Clipboard feed.
 */
@Composable
fun PeerFilterStrip(
    peers: List<PeerInfo>,
    selectedPeerId: String?,
    onSelectPeer: (String?) -> Unit,
    modifier: Modifier = Modifier
) {
    if (peers.isEmpty()) return
    val c = UniSyncTheme.colors
    val ordered = remember(peers) {
        peers.distinctBy { it.deviceId }.sortedWith(
            compareByDescending<PeerInfo> { it.isSelf }
                .thenByDescending { it.connected }
                .thenByDescending { it.seenOnLan }
                .thenBy { it.deviceName.lowercase(Locale.ROOT) }
        )
    }

    LazyRow(
        modifier = modifier
            .fillMaxWidth()
            .selectableGroup(),
        contentPadding = PaddingValues(horizontal = UniSyncSpacing.screen),
        horizontalArrangement = Arrangement.spacedBy(10.dp)
    ) {
        item(key = "peer-all") {
            val selected = selectedPeerId == null
            Column(
                modifier = Modifier
                    .widthIn(min = 48.dp, max = 64.dp)
                    .heightIn(min = 48.dp)
                    .clip(RoundedCornerShape(12.dp))
                    .selectable(selected = selected, role = Role.RadioButton) { onSelectPeer(null) }
                    .padding(horizontal = 4.dp, vertical = 2.dp)
                    .semantics {
                        contentDescription = "All devices" + if (selected) ", selected" else ""
                    },
                horizontalAlignment = Alignment.CenterHorizontally,
                verticalArrangement = Arrangement.spacedBy(3.dp)
            ) {
                PeerAvatarCircle(
                    icon = UniSyncIcons.Circle,
                    selected = selected,
                    online = true,
                    showDot = false,
                    avatarSize = 34.dp
                )
                Text(
                    text = "All",
                    style = UniSyncMicroName,
                    color = if (selected) c.accent.fg else c.text.tertiary,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    textAlign = TextAlign.Center
                )
            }
        }
        items(ordered, key = { it.deviceId }) { peer ->
            val selected = selectedPeerId == peer.deviceId
            val displayName = if (peer.isSelf) "This phone" else peer.deviceName.ifBlank { "Device" }
            val stateWord = when {
                peer.isSelf || peer.connected -> "online"
                peer.seenOnLan -> "nearby"
                else -> "offline"
            }
            Column(
                modifier = Modifier
                    .widthIn(min = 48.dp, max = (92 * LocalDensity.current.fontScale).dp)
                    .heightIn(min = 48.dp)
                    .clip(RoundedCornerShape(12.dp))
                    .selectable(selected = selected, role = Role.RadioButton) {
                        onSelectPeer(if (selected) null else peer.deviceId)
                    }
                    .padding(horizontal = 4.dp, vertical = 2.dp)
                    .semantics {
                        contentDescription = "$displayName, $stateWord"
                    },
                horizontalAlignment = Alignment.CenterHorizontally,
                verticalArrangement = Arrangement.spacedBy(3.dp)
            ) {
                PeerAvatarCircle(
                    icon = peerPlatformIcon(peer.platform),
                    selected = selected,
                    online = peer.isSelf || peer.connected,
                    nearby = peer.seenOnLan,
                    showDot = true,
                    avatarSize = 34.dp,
                    dotSize = 5.dp
                )
                Text(
                    text = displayName,
                    modifier = Modifier.clearAndSetSemantics {},
                    style = UniSyncMicroName,
                    color = if (selected) c.accent.fg else c.text.tertiary,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    textAlign = TextAlign.Center
                )
            }
        }
    }
}

/**
 * Material 3 `ModalBottomSheet` displaying the per-device delivery receipt breakdown
 * (`Origin`, `Cached`, `Sleeping · Queued`, `On demand`) when tapping a [DeliveryReceiptBadge].
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun DeliveryReceiptSheet(
    state: DeliveryReceiptState,
    entries: List<PeerDeliveryEntry>,
    onDismiss: () -> Unit,
    onDownload: (() -> Unit)? = null,
    onKeepOffline: (() -> Unit)? = null
) {
    val c = UniSyncTheme.colors
    val sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true)
    val badgeStyle = when (state) {
        is DeliveryReceiptState.AllDevices -> PillStyle.ACCENT
        is DeliveryReceiptState.SizeLimit -> PillStyle.WARNING
        is DeliveryReceiptState.Online -> PillStyle.INFO
        is DeliveryReceiptState.Local -> PillStyle.NEUTRAL
    }

    ModalBottomSheet(
        onDismissRequest = onDismiss,
        sheetState = sheetState,
        shape = RoundedCornerShape(topStart = 28.dp, topEnd = 28.dp),
        containerColor = c.surface.base,
        contentColor = c.text.primary,
        scrimColor = c.scrim,
        dragHandle = { BottomSheetDefaults.DragHandle(color = c.border.control) }
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = UniSyncSpacing.screen)
                .navigationBarsPadding(),
            verticalArrangement = Arrangement.spacedBy(12.dp)
        ) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(10.dp)
            ) {
                DeliveryReceiptBadge(state = state, onClick = null)
                Column(Modifier.weight(1f)) {
                    Text(
                        text = "Delivery receipts",
                        style = MaterialTheme.typography.titleMedium,
                        color = c.text.primary
                    )
                    Text(
                        text = deliveryReceiptSummary(state),
                        style = UniSyncCaption,
                        color = c.text.secondary
                    )
                }
                UniSyncPill(
                    text = deliveryReceiptPillLabel(state),
                    style = badgeStyle,
                    uppercase = false
                )
            }

            UniSyncCard(
                modifier = Modifier.fillMaxWidth(),
                containerColor = c.surface.raised,
                contentPadding = PaddingValues(vertical = 4.dp)
            ) {
                entries.forEachIndexed { index, entry ->
                    if (index > 0) {
                        HorizontalDivider(
                            color = c.border.subtle,
                            modifier = Modifier.padding(horizontal = 12.dp)
                        )
                    }
                    Row(
                        modifier = Modifier
                            .fillMaxWidth()
                            .padding(horizontal = 12.dp, vertical = 10.dp),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(12.dp)
                    ) {
                        PeerAvatarCircle(
                            icon = peerPlatformIcon(entry.platform),
                            selected = entry.status == PeerDeliveryStatus.ORIGIN,
                            online = entry.connected,
                            showDot = true,
                            avatarSize = 32.dp,
                            dotSize = 5.dp,
                            cutoutColor = c.surface.raised
                        )
                        Column(Modifier.weight(1f)) {
                            Row(
                                verticalAlignment = Alignment.CenterVertically,
                                horizontalArrangement = Arrangement.spacedBy(6.dp)
                            ) {
                                Text(
                                    text = entry.deviceName,
                                    style = MaterialTheme.typography.labelLarge,
                                    color = c.text.primary,
                                    maxLines = 1,
                                    overflow = TextOverflow.Ellipsis,
                                    modifier = Modifier.weight(1f, fill = false)
                                )
                                if (entry.isSelf) {
                                    UniSyncPill("This device", style = PillStyle.NEUTRAL, uppercase = false)
                                }
                            }
                            Text(
                                text = platformLabel(entry.platform),
                                style = UniSyncCaption,
                                color = c.text.tertiary
                            )
                        }
                        val statusStyle = when (entry.status) {
                            PeerDeliveryStatus.ORIGIN -> PillStyle.ACCENT
                            PeerDeliveryStatus.CACHED, PeerDeliveryStatus.CONFIRMED, PeerDeliveryStatus.METADATA -> PillStyle.SUCCESS
                            PeerDeliveryStatus.ON_DEMAND -> PillStyle.WARNING
                            PeerDeliveryStatus.GATED, PeerDeliveryStatus.ONLINE_UNCONFIRMED,
                            PeerDeliveryStatus.OFFLINE_UNCONFIRMED -> PillStyle.NEUTRAL
                        }
                        UniSyncPill(
                            text = entry.status.label,
                            style = statusStyle,
                            uppercase = false
                        )
                    }
                }
            }

            if (state is DeliveryReceiptState.SizeLimit && (onDownload != null || onKeepOffline != null)) {
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    horizontalArrangement = Arrangement.spacedBy(8.dp)
                ) {
                    if (onDownload != null) {
                        Button(
                            onClick = {
                                onDownload()
                                onDismiss()
                            },
                            shape = CircleShape,
                            colors = ButtonDefaults.buttonColors(
                                containerColor = c.accent.solid,
                                contentColor = c.accent.onSolid
                            ),
                            modifier = Modifier
                                .weight(1f)
                                .heightIn(min = 48.dp)
                        ) {
                            Text("Download")
                        }
                    }
                    if (onKeepOffline != null) {
                        OutlinedButton(
                            onClick = {
                                onKeepOffline()
                                onDismiss()
                            },
                            shape = CircleShape,
                            modifier = Modifier
                                .weight(1f)
                                .heightIn(min = 48.dp)
                        ) {
                            Text("Keep offline", color = c.text.primary)
                        }
                    }
                }
            }

            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.SpaceBetween,
                verticalAlignment = Alignment.CenterVertically
            ) {
                Text(
                    text = "End-to-end encrypted",
                    style = UniSyncCaption,
                    color = c.text.tertiary
                )
                UniSyncPill("E2EE", style = PillStyle.SUCCESS)
            }
            Spacer(Modifier.height(8.dp))
        }
    }
}
