package org.unisync.android.ui.components

import android.os.Build
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxScope
import androidx.compose.foundation.layout.padding
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.blur
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.draw.drawWithContent
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.isSpecified
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.drawscope.translate
import androidx.compose.ui.graphics.layer.GraphicsLayer
import androidx.compose.ui.graphics.layer.drawLayer
import androidx.compose.ui.graphics.rememberGraphicsLayer
import androidx.compose.ui.layout.onGloballyPositioned
import androidx.compose.ui.layout.positionInRoot
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.unit.dp
import org.unisync.android.ui.theme.UniSyncTheme

internal fun Modifier.dockClearance() = padding(top = 8.dp, bottom = 4.dp)

/** Leave scroll space for the measured dock, including system gestures, at the end of a list. */
internal val LocalDockInset = staticCompositionLocalOf { 0.dp }
internal val LocalDockBackdrop = staticCompositionLocalOf<DockBackdrop?> { null }

/** Reuse the screen's display list. Only the small area inside the dock gets a blur effect. */
internal class DockBackdrop(val layer: GraphicsLayer) {
    var origin by mutableStateOf(Offset.Unspecified)
        private set

    val source = Modifier
        .onGloballyPositioned { origin = it.positionInRoot() }
        .drawWithContent {
            layer.record { this@drawWithContent.drawContent() }
            drawLayer(layer)
        }
}

@Composable
internal fun rememberDockBackdrop(enabled: Boolean): DockBackdrop? {
    if (!enabled || Build.VERSION.SDK_INT < 31 || !LocalView.current.isHardwareAccelerated) return null
    val layer = rememberGraphicsLayer()
    return remember(layer) { DockBackdrop(layer) }
}

@Composable
internal fun BoxScope.DockGlass() {
    val c = UniSyncTheme.colors
    val backdrop = LocalDockBackdrop.current
    if (backdrop != null) {
        var origin by remember { mutableStateOf(Offset.Unspecified) }
        Box(
            Modifier.matchParentSize()
                .onGloballyPositioned { origin = it.positionInRoot() }
                .blur(16.dp)
                .drawBehind {
                    if (origin.isSpecified && backdrop.origin.isSpecified) {
                        val offset = backdrop.origin - origin
                        translate(offset.x, offset.y) { drawLayer(backdrop.layer) }
                    }
                }
        )
    }
    // Stronger tint on older Android and software canvases keeps text legible over images.
    val tint = c.surface.floating.copy(alpha = when {
        backdrop == null -> 0.965f
        c.isDark -> 0.78f
        else -> 0.82f
    })
    Box(
        Modifier.matchParentSize().background(tint).background(
            Brush.verticalGradient(
                listOf(
                    Color.White.copy(alpha = if (c.isDark) 0.085f else 0.38f),
                    Color.Transparent,
                    c.accent.solid.copy(alpha = 0.035f)
                )
            )
        )
    )
}
