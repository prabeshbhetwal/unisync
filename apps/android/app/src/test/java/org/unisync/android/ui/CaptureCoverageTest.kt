package org.unisync.android.ui

import org.junit.Assert.assertEquals
import org.junit.Test
import org.unisync.android.ui.state.CaptureCoverage
import org.unisync.android.ui.state.CaptureLayers
import org.unisync.android.ui.state.coverage

class CaptureCoverageTest {
    @Test
    fun keyboardCountsOnlyWhileItIsSelected() {
        assertEquals(CaptureCoverage.BASIC, CaptureLayers(false, imeEnabled = true, imeDefault = false).coverage())
        assertEquals(CaptureCoverage.SHORTCUTS, CaptureLayers(true, imeEnabled = true, imeDefault = false).coverage())
        assertEquals(CaptureCoverage.KEYBOARD, CaptureLayers(true, imeEnabled = true, imeDefault = true).coverage())
    }
}
