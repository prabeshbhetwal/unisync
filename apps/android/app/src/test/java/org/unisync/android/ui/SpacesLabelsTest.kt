package org.unisync.android.ui

import org.junit.Assert.assertEquals
import org.junit.Test
import org.unisync.android.ui.screens.MatchKind
import org.unisync.android.ui.screens.captureDestinationLabel
import org.unisync.android.ui.screens.deviceRoleLabel
import org.unisync.android.ui.screens.spaceViewLabel

class SpacesLabelsTest {
    @Test
    fun captureLabelExplainsFallbackAndOverrides() {
        assertEquals("New clips without a matching rule are captured in Work.", captureDestinationLabel("dual", "work", false))
        assertEquals("New clips without a matching rule are captured in Personal.", captureDestinationLabel("dual", "both", false))
        assertEquals("New clips are captured in Personal because of this device’s role.", captureDestinationLabel("personal", "work", false))
        assertEquals("New clips are captured in Work while Work Safe is on.", captureDestinationLabel("personal", "personal", true))
    }

    @Test
    fun historyViewAndDeviceRoleUseDistinctLabels() {
        assertEquals("Work", spaceViewLabel("work"))
        assertEquals("Work only", deviceRoleLabel("work"))
        assertEquals("Both spaces", deviceRoleLabel("dual"))
    }

    @Test
    fun newRulesOfferTheSourcesAndroidCanMatch() {
        assertEquals(
            listOf(MatchKind.APP, MatchKind.DOMAIN, MatchKind.SCHEDULE),
            MatchKind.entries.filter { it.supportedOnAndroid }
        )
    }
}
