package org.unisync.android.ui

import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.unit.IntSize
import org.junit.Assert.assertEquals
import org.junit.Test
import org.unisync.android.ui.components.ClipZoom
import org.unisync.android.ui.components.parseClipTags

class ClipDetailControlsTest {
    @Test
    fun tagsCanBeEditedDeduplicatedOrCleared() {
        assertEquals(listOf("North", "Field notes"), parseClipTags(" North, ,Field notes ,North,"))
        assertEquals(emptyList<String>(), parseClipTags(" , , "))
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
