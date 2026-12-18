package org.unisync.android.ui.components

import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.gestures.detectTransformGestures
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.systemBarsPadding
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.unit.IntSize
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties

internal data class ClipZoom(val scale: Float = 1f, val offset: Offset = Offset.Zero) {
    fun transform(view: IntSize, image: IntSize, focus: Offset, pan: Offset, zoom: Float): ClipZoom {
        val next = (scale * zoom).coerceIn(1f, 8f)
        if (next == 1f) return ClipZoom()
        // Keep the point under the fingers fixed, then clamp to the fitted image's edges.
        val center = Offset(view.width / 2f, view.height / 2f)
        val shift = offset + pan + (focus - center - offset) * (1f - next / scale)
        val fit = minOf(view.width.toFloat() / image.width, view.height.toFloat() / image.height)
        val dx = ((image.width * fit * next - view.width) / 2f).coerceAtLeast(0f)
        val dy = ((image.height * fit * next - view.height) / 2f).coerceAtLeast(0f)
        return ClipZoom(next, Offset(shift.x.coerceIn(-dx, dx), shift.y.coerceIn(-dy, dy)))
    }
}

@Composable
internal fun ClipImageViewer(bitmap: ImageBitmap, name: String?, onClose: () -> Unit) {
    var zoom by remember(bitmap) { mutableStateOf(ClipZoom()) }
    val image = IntSize(bitmap.width, bitmap.height)
    Dialog(
        onDismissRequest = onClose,
        properties = DialogProperties(usePlatformDefaultWidth = false, decorFitsSystemWindows = false)
    ) {
        Box(Modifier.fillMaxSize().background(Color.Black)) {
            Image(
                bitmap = bitmap,
                contentDescription = name ?: "Clipboard image",
                contentScale = ContentScale.Fit,
                modifier = Modifier.fillMaxSize()
                    .pointerInput(bitmap) {
                        detectTransformGestures { focus, pan, factor, _ ->
                            zoom = zoom.transform(size, image, focus, pan, factor)
                        }
                    }
                    .pointerInput(bitmap) {
                        detectTapGestures(onDoubleTap = { tap ->
                            zoom = if (zoom.scale > 1f) ClipZoom()
                            else zoom.transform(size, image, tap, Offset.Zero, 3f)
                        })
                    }
                    .graphicsLayer {
                        scaleX = zoom.scale
                        scaleY = zoom.scale
                        translationX = zoom.offset.x
                        translationY = zoom.offset.y
                    }
            )
            Row(Modifier.align(Alignment.TopEnd).systemBarsPadding().background(Color.Black.copy(alpha = 0.7f))) {
                TextButton(onClick = { zoom = if (zoom.scale > 1f) ClipZoom() else ClipZoom(3f) }) {
                    Text(if (zoom.scale > 1f) "Reset" else "Zoom in", color = Color.White)
                }
                UniSyncIconButton(UniSyncIcons.Close, "Close image", onClick = onClose, tint = Color.White)
            }
        }
    }
}
