package org.unisync.android.ui.components

import androidx.compose.foundation.Canvas
import androidx.compose.foundation.layout.size
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.StrokeJoin
import androidx.compose.ui.graphics.drawscope.DrawScope
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.graphics.drawscope.clipPath
import androidx.compose.ui.graphics.drawscope.withTransform
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import org.unisync.android.ui.theme.UniSyncTheme

/**
 * The "Linked Clipboards" brand mark (assets/icon.svg, 512 grid) drawn natively:
 * two interlocking clipboard cards with true cut-out gaps, the circle-key keyhole in their
 * overlap, on the teal → indigo squircle. The brand gradient lives only here and in the
 * onboarding hero (DESIGN.md §2.1).
 */
@Composable
fun UniSyncMark(size: Dp = 32.dp, modifier: Modifier = Modifier) {
    val brand = UniSyncTheme.colors.brand
    Canvas(
        modifier = modifier
            .size(size)
            .semantics { contentDescription = "UniSync" }
    ) {
        drawUniSyncMark(brand.from, brand.via, brand.to)
    }
}

private fun squirclePath(): Path = Path().apply {
    moveTo(256f, 0f)
    cubicTo(437f, 0f, 512f, 75f, 512f, 256f)
    cubicTo(512f, 437f, 437f, 512f, 256f, 512f)
    cubicTo(75f, 512f, 0f, 437f, 0f, 256f)
    cubicTo(0f, 75f, 75f, 0f, 256f, 0f)
    close()
}

private fun keyholePath(): Path = Path().apply {
    // Round head
    addOval(Rect(center = Offset(256f, 248f), radius = 16f))
    // Tapered stem
    moveTo(249f, 262.4f)
    lineTo(263f, 262.4f)
    lineTo(266f, 284f)
    lineTo(246f, 284f)
    close()
}

private fun DrawScope.drawUniSyncMark(from: Color, via: Color, to: Color) {
    val s = this.size.minDimension / 512f
    val gradient = Brush.linearGradient(
        colors = listOf(from, via, to),
        start = Offset(56f, 40f),
        end = Offset(456f, 472f)
    )
    val white = Color.White
    val round = CornerRadius(44f, 44f)
    val cardA = Offset(128f, 122f)
    val cardB = Offset(208f, 186f)
    val cardSize = Size(176f, 208f)
    val stroke = Stroke(width = 40f, join = StrokeJoin.Round)
    val gap = Stroke(width = 64f, join = StrokeJoin.Round)

    withTransform({ scale(scaleX = s, scaleY = s, pivot = Offset.Zero) }) {
        drawPath(squirclePath(), brush = gradient)

        // Two interlocked cards
        drawRoundRect(color = white, topLeft = cardA, size = cardSize, cornerRadius = round, style = stroke)
        drawRoundRect(color = white, topLeft = cardB, size = cardSize, cornerRadius = round, style = stroke)

        // Lower-left crossing: card B passes over card A (cut A with the tile gradient, redraw B)
        clipPath(Path().apply { addOval(Rect(center = Offset(208f, 330f), radius = 50f)) }) {
            drawRoundRect(brush = gradient, topLeft = cardB, size = cardSize, cornerRadius = round, style = gap)
            drawRoundRect(color = white, topLeft = cardB, size = cardSize, cornerRadius = round, style = stroke)
        }
        // Upper-right crossing: card A passes over card B
        clipPath(Path().apply { addOval(Rect(center = Offset(304f, 186f), radius = 50f)) }) {
            drawRoundRect(brush = gradient, topLeft = cardA, size = cardSize, cornerRadius = round, style = gap)
            drawRoundRect(color = white, topLeft = cardA, size = cardSize, cornerRadius = round, style = stroke)
        }

        // Clipboard clip on card A
        drawRoundRect(
            color = white,
            topLeft = Offset(172f, 94f),
            size = Size(88f, 52f),
            cornerRadius = CornerRadius(26f, 26f)
        )
        // Keyhole in the shared overlap (the circle key)
        drawPath(keyholePath(), color = white)
    }
}
