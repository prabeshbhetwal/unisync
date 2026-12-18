package org.unisync.android.ui

import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import org.unisync.android.nativebridge.UpdateCheckInfo

class UpdatePromptTest {
    @Test
    fun dismissalAppliesOnlyToTheAdvertisedRelease() {
        val check = UpdateCheckInfo("0.7.1", "0.8.0", true, true, "Notes", null)
        assertTrue(check.shouldPrompt(null))
        assertFalse(check.shouldPrompt("0.8.0"))
        assertTrue(check.copy(latestVersion = "0.8.1").shouldPrompt("0.8.0"))
        assertFalse(check.copy(updateAvailable = false).shouldPrompt(null))
        assertFalse(check.copy(currentVersion = "0.8.0").shouldPrompt(null))
    }
}
