package org.unisync.android.ui

import androidx.compose.ui.graphics.luminance
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import org.unisync.android.nativebridge.FileTransfer
import org.unisync.android.ui.screens.isIncomingOffer
import org.unisync.android.ui.screens.settingsSearchMatches
import org.unisync.android.ui.screens.statusLabel
import org.unisync.android.ui.theme.PaperGraphite

class AndroidDesignTest {
    @Test
    fun settingsSearchAcceptsFullLabelsAndKeywords() {
        val names = arrayOf("Spaces & privacy", "Fetch link titles", "Link previews")
        assertTrue(settingsSearchMatches("  FETCH link titles ", *names))
        assertTrue(settingsSearchMatches("privacy previews", *names))
        assertFalse(settingsSearchMatches("camera permission", *names))
    }

    @Test
    fun clipboardAndFloatingSurfacesHaveSeparateDepthSteps() {
        for (dark in listOf(false, true)) {
            val surfaces = PaperGraphite.surfaces(dark)
            val steps = listOf(surfaces.canvas, surfaces.base, surfaces.raised, surfaces.floating)
            assertTrue(steps.zipWithNext().all { (behind, above) -> behind.luminance() < above.luminance() })
            assertTrue(surfaces.recess.luminance() < surfaces.base.luminance())
        }
    }

    @Test
    fun onlyIncomingOffersAskForAcceptance() {
        val incoming = FileTransfer("example", "incoming", "peer", "Device", 1, 0, 10L, 0L, 0L,
            "offered", null, null, null, emptyList())
        val outgoing = incoming.copy(direction = "outgoing")
        assertTrue(incoming.isIncomingOffer())
        assertEquals("Ready to accept", incoming.statusLabel())
        assertFalse(outgoing.isIncomingOffer())
        assertEquals("Waiting for acceptance", outgoing.statusLabel())
        assertEquals("Receiving", incoming.copy(status = "transferring").statusLabel())
        assertEquals("Sent", outgoing.copy(status = "completed").statusLabel())
    }
}
