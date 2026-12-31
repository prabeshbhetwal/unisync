package org.unisync.android.ui

import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.unit.IntRect
import androidx.compose.ui.unit.IntSize
import org.junit.Assert.assertEquals
import org.junit.Test
import org.unisync.android.ui.components.ClipZoom
import org.unisync.android.ui.components.parseClipTags
import org.unisync.android.ui.components.readingScale
import org.unisync.android.ui.components.window

class ClipDetailControlsTest {
    @Test
    fun tagsCanBeEditedDeduplicatedOrCleared() {
        assertEquals(listOf("North", "Field notes"), parseClipTags(" North, ,Field notes ,North,"))
        assertEquals(emptyList<String>(), parseClipTags(" , , "))
    }

    @Test
    fun scrollCaptureCanFillTheWidthAndReachTheVeryLastLine() {
        val view = IntSize(400, 800)
        val preview = IntSize(160, 3840)
        val original = IntSize(1600, 38400)
        val scale = readingScale(view, preview)
        assertEquals(12f, scale, 0.001f)
        val first = ClipZoom().transform(view, preview, Offset(200f, 0f), Offset.Zero, scale)
        val top = checkNotNull(first.window(view, preview, original))
        assertEquals(IntRect(0, 0, 1600, 3200), top.source)
        val last = first.transform(view, preview, Offset.Zero, Offset(0f, -20_000f), 1f)
        val bottom = checkNotNull(last.window(view, preview, original))
        assertEquals(IntRect(0, 35200, 1600, 38400), bottom.source)
        assertEquals(IntRect(0, 0, 400, 800), bottom.destination)
        assertEquals(ClipZoom(), last.transform(view, preview, Offset.Zero, Offset.Zero, 0.01f))
    }

    @Test
    fun zoomKeepsLetterboxedImagesCenteredAndClipsOnlyTheVisibleSource() {
        val view = IntSize(600, 800)
        val size = IntSize(1200, 400)
        val crop = checkNotNull(ClipZoom(2f).window(view, size, size))
        assertEquals(IntRect(300, 0, 900, 400), crop.source)
        assertEquals(IntRect(0, 200, 600, 600), crop.destination)
        assertEquals(null, ClipZoom().window(IntSize.Zero, size, size))
    }

    @Test
    fun zoomTracksFocusAndClampsPanToTheFittedImage() {
        val view = IntSize(400, 400)
        val image = IntSize(1600, 800)
        val focus = Offset(300f, 250f)
        val zoomed = ClipZoom().transform(view, image, focus, Offset.Zero, 2f)
        assertEquals(-100f, zoomed.offset.x, 0.001f)
        assertEquals(0f, zoomed.offset.y, 0.001f)
        val panned = zoomed.transform(view, image, focus, Offset(5000f, -5000f), 8f)
        assertEquals(ClipZoom(8f, Offset(1400f, -600f)), panned)
        assertEquals(ClipZoom(), panned.transform(view, image, focus, Offset.Zero, 0.01f))
    }
}
