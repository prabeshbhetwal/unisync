package org.unisync.android.ui.components

import android.animation.ValueAnimator
import androidx.compose.animation.core.LinearEasing
import androidx.compose.animation.core.RepeatMode
import androidx.compose.animation.core.animateFloat
import androidx.compose.animation.core.infiniteRepeatable
import androidx.compose.animation.core.rememberInfiniteTransition
import androidx.compose.animation.core.tween
import androidx.compose.foundation.BorderStroke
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
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.sizeIn
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.minimumInteractiveComponentSize
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.rotate
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Shape
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import org.unisync.android.ui.state.E2eeChipModel
import org.unisync.android.ui.state.E2eeState
import org.unisync.android.ui.state.TransportTier
import org.unisync.android.ui.theme.ChipTone
import org.unisync.android.ui.theme.UniSyncMicro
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

/** `micro` section label (`PINNED`, `TODAY`, …) in `text.tertiary`. */
@Composable
fun SectionLabel(text: String, modifier: Modifier = Modifier) {
    Text(
        text = text.uppercase(Locale.ROOT),
        style = UniSyncMicro,
        color = UniSyncTheme.colors.text.tertiary,
        modifier = modifier.padding(horizontal = 4.dp, vertical = 4.dp)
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
    uppercase: Boolean = true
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
    val t = UniSyncTheme.colors.transport
    return when (tier) {
        TransportTier.LAN -> t.lan
        TransportTier.MESH -> t.meshVpn
        TransportTier.P2P -> t.p2p
        TransportTier.RELAY -> t.relay
        TransportTier.SEEN_LAN -> t.lan
        TransportTier.OFFLINE -> t.offline
    }
}

/** Transport badge: 6 dp dot + `micro` label on `surface.overlay`, min height 18 dp, radius full. */
@Composable
fun TransportBadge(tier: TransportTier, modifier: Modifier = Modifier) {
    val color = transportColor(tier)
    Row(
        modifier = modifier
            .heightIn(min = 18.dp)
            .clip(CircleShape)
            .background(UniSyncTheme.colors.surface.overlay)
            .padding(horizontal = 7.dp, vertical = 2.dp)
            .semantics { contentDescription = "Transport: ${tier.label}" },
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(5.dp)
    ) {
        Box(
            Modifier
                .size(6.dp)
                .clip(CircleShape)
                .background(color)
        )
        Text(text = tier.label.uppercase(Locale.ROOT), style = UniSyncMicro, color = color, maxLines = 1)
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
                style = MaterialTheme.typography.labelSmall,
                color = tone.fg,
                maxLines = 1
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
    iconSize: Dp = 22.dp
) {
    Box(
        modifier = modifier
            .minimumInteractiveComponentSize()
            .size(UniSyncSpacing.hitTarget)
            .clip(CircleShape)
            .clickable(role = Role.Button, onClick = onClick),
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
                if (icon != null) {
                    Icon(icon(option), contentDescription = null, tint = fg, modifier = Modifier.size(16.dp))
                    Spacer(Modifier.width(6.dp))
                }
                Text(
                    text = label(option),
                    style = MaterialTheme.typography.labelLarge,
                    color = fg,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis
                )
            }
        }
    }
}
