package org.unisync.android.ui

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Assert.assertNull
import org.junit.Test
import org.unisync.android.ui.screens.InboxSenderFilter
import org.unisync.android.ui.screens.initialDispatchTeamId
import org.unisync.android.ui.screens.transferHistoryIndex

class TeamDestinationDefaultsTest {
    @Test
    fun respectsCurrentTeamAndRequiresAChoiceWhenThereIsNoCurrentTeam() {
        assertEquals("work", initialDispatchTeamId(listOf("family", "work"), "work"))
        assertNull(initialDispatchTeamId(listOf("family", "work"), null))
        assertNull(initialDispatchTeamId(listOf("family", "work"), "stale"))
        assertEquals("work", initialDispatchTeamId(listOf("work"), null))
        assertNull(initialDispatchTeamId(emptyList(), "stale"))
    }

    @Test
    fun shelfInboxFiltersByTeamAndBothSenderNames() {
        val filter = InboxSenderFilter("team-a", "Alex", "Phone", "Alex · Phone")
        assertTrue(filter.matches("team-a", "Alex", "Phone"))
        assertFalse(filter.matches("team-a", "Alex", "Laptop"))
        assertFalse(filter.matches("team-a", "Morgan", "Phone"))
        assertFalse(filter.matches("team-b", "Alex", "Phone"))
    }

    @Test
    fun transferHistoryFollowsSendAndReceivingPlusAnyIncomingOffers() {
        assertEquals(2, transferHistoryIndex(0))
        assertEquals(4, transferHistoryIndex(1))
        assertEquals(7, transferHistoryIndex(4))
    }
}
