package org.unisync.android.ui.components

import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.graphics.BitmapRegionDecoder
import android.graphics.Rect
import android.os.Build
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.runtime.snapshotFlow
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.unit.IntRect
import androidx.compose.ui.unit.IntSize
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.collectLatest
import kotlinx.coroutines.withContext
import org.unisync.android.clipboard.ClipboardFiles
import org.unisync.android.clipboard.MAX_SCREENSHOT_BYTES
import org.unisync.android.clipboard.previewSampleSize
import org.unisync.android.nativebridge.PasteItem
import org.unisync.android.ui.state.ImageThumbnailCache
import java.io.File
import java.lang.OutOfMemoryError
import kotlin.math.ceil
import kotlin.math.floor
import kotlin.math.roundToInt

internal data class ZoomWindow(val source: IntRect, val destination: IntRect)

/** Project the visible part of the fitted preview back onto the original, rounding outwards. */
internal fun ClipZoom.window(view: IntSize, preview: IntSize, original: IntSize): ZoomWindow? {
    if (view.width <= 0 || view.height <= 0 || preview.width <= 0 || preview.height <= 0 ||
        original.width <= 0 || original.height <= 0) return null
    val fit = minOf(view.width.toFloat() / preview.width, view.height.toFloat() / preview.height) * scale
    val left = (view.width - preview.width * fit) / 2 + offset.x
    val top = (view.height - preview.height * fit) / 2 + offset.y
    val sx = preview.width * fit / original.width
    val sy = preview.height * fit / original.height
    val source = IntRect(
        floor(-left / sx).toInt().coerceAtLeast(0),
        floor(-top / sy).toInt().coerceAtLeast(0),
        ceil((view.width - left) / sx).toInt().coerceAtMost(original.width),
        ceil((view.height - top) / sy).toInt().coerceAtMost(original.height)
    )
    if (source.isEmpty) return null
    return ZoomWindow(source, IntRect(
        (left + source.left * sx).roundToInt(), (top + source.top * sy).roundToInt(),
        (left + source.right * sx).roundToInt(), (top + source.bottom * sy).roundToInt()
    ))
}

internal data class ZoomRegion(val bitmap: Bitmap, val destination: IntRect)

@Suppress("DEPRECATION")
internal fun decodeZoomRegion(file: File, view: IntSize, preview: IntSize, zoom: ClipZoom): ZoomRegion? {
    val decoder = if (Build.VERSION.SDK_INT >= 31) BitmapRegionDecoder.newInstance(file.path)
        else BitmapRegionDecoder.newInstance(file.path, false) ?: return null
    try {
        val window = zoom.window(view, preview, IntSize(decoder.width, decoder.height)) ?: return null
        val area = window.source
        val options = BitmapFactory.Options().apply {
            // Keep the overlay bounded even when a very large page has only been slightly enlarged.
            inSampleSize = previewSampleSize(area.width, area.height, 2160, 4096)
        }
        val rect = Rect(area.left, area.top, area.right, area.bottom)
        return decoder.decodeRegion(rect, options)?.let { ZoomRegion(it, window.destination) }
    } finally {
        decoder.recycle()
    }
}

/** Leave the sampled preview in place during gestures and when the original isn't cached. */
@Composable
internal fun ZoomDetail(item: PasteItem, view: IntSize, preview: IntSize, zoom: () -> ClipZoom) {
    if (view == IntSize.Zero || item.primaryType != "Image" || !item.blobCached ||
        item.totalSizeBytes !in 1..MAX_SCREENSHOT_BYTES) return
    val context = LocalContext.current.applicationContext
    var region by remember(item.id, view, preview) { mutableStateOf<ZoomRegion?>(null) }
    LaunchedEffect(item.id, view, preview) {
        snapshotFlow(zoom).collectLatest { position ->
            region = null
            if (position.scale <= 1f) return@collectLatest
            delay(140)
            region = withContext(ImageThumbnailCache.previewIo) {
                try {
                    val file = ClipboardFiles.get(context, item).singleOrNull()?.file ?: return@withContext null
                    if (file.length() != item.totalSizeBytes) return@withContext null
                    decodeZoomRegion(file, view, preview, position)
                } catch (cancelled: CancellationException) {
                    throw cancelled
                } catch (_: Exception) {
                    null
                } catch (_: OutOfMemoryError) {
                    null
                }
            }
        }
    }
    region?.let { tile ->
        val bitmap = remember(tile) { tile.bitmap.asImageBitmap() }
        Canvas(Modifier.fillMaxSize()) {
            drawImage(bitmap, dstOffset = tile.destination.topLeft, dstSize = tile.destination.size)
        }
    }
}
