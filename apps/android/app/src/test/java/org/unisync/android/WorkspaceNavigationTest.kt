package org.unisync.android

import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertNull
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.unisync.android.ui.AppTab
import org.unisync.android.ui.WorkspaceSummary

@RunWith(RobolectricTestRunner::class)
class WorkspaceNavigationTest {
    @Test
    fun personalCircleAndTeamsHaveSeparateDestinations() {
        assertEquals("Teams", AppTab.TEAMS.label)
        assertNotEquals(AppTab.CIRCLE.selectedIcon, AppTab.TEAMS.selectedIcon)
        assertEquals(5, AppTab.entries.count { it != AppTab.CAPTURE })
    }

    @Test
    fun summarySeparatesInvitesFromDeliveriesAndShowsWorkSafe() {
        val summary = WorkspaceSummary.from(JSONObject()
            .put("requests", 1).put("unread", 2).put("offers", 3)
            .put("spaces", true).put("scope", "work").put("work_safe", true))
        assertEquals(1, summary.requests)
        assertEquals(5, summary.inbox)
        assertEquals("Work Safe", summary.space)
        assertNull(WorkspaceSummary.from(JSONObject()).space)
    }
}
