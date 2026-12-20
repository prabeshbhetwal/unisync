package org.unisync.android.ui

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.unisync.android.ui.screens.HOST_CHOOSES_TEAM
import org.unisync.android.ui.screens.NearbyTeamJoin
import org.unisync.android.ui.screens.TeamJoinReceipt

class TeamsNearbyJoinTest {
    private val requestId = "guest-request"
    private val teamId = "host-selected-team"
    private val receipt = TeamJoinReceipt(requestId, teamId)
    private val pending = NearbyTeamJoin(requestId, waiting = true)

    @Test
    fun stateRecoversAnOutgoingPromptAfterReopeningTeams() {
        val recovered = NearbyTeamJoin().update(requestId, null, emptySet())
        assertEquals(pending, recovered.tracking)
        assertNull(recovered.joinedTeam)
        assertFalse(recovered.ended)
    }

    @Test
    fun matchingReceiptWinsOverAStalePromptAndSelectsTheActualTeam() {
        val update = pending.update(requestId, receipt, setOf(teamId))
        assertEquals(teamId, update.joinedTeam)
        assertEquals(NearbyTeamJoin(), update.tracking)
        assertFalse(update.ended)

        val repeated = update.tracking.update(requestId, receipt, setOf(teamId))
        assertEquals(NearbyTeamJoin(), repeated.tracking)
        assertNull(repeated.joinedTeam)
    }

    @Test
    fun unrelatedReceiptOrMembershipDoesNotConfirmTheRequest() {
        val activeTeams = setOf(teamId, HOST_CHOOSES_TEAM)
        assertNull(pending.update(null, null, activeTeams).joinedTeam)
        assertNull(pending.update(null, TeamJoinReceipt("other-request", teamId), activeTeams).joinedTeam)
        assertNull(pending.update(null, TeamJoinReceipt(requestId, HOST_CHOOSES_TEAM), activeTeams).joinedTeam)
        assertNull(pending.update(null, receipt, emptySet()).joinedTeam)
    }

    @Test
    fun successfulCancellationClearsTrackingWithoutAnEndedNotice() {
        val update = pending.cancel(requestId).update(null, null, emptySet())
        assertEquals(NearbyTeamJoin(), update.tracking)
        assertNull(update.joinedTeam)
        assertFalse(update.ended)
    }

    @Test
    fun failedCancellationWaitsForTheNativeOutcomeAndCanStillConfirmALateJoin() {
        val stillWaiting = pending.update(requestId, null, emptySet())
        assertEquals(pending, stillWaiting.tracking)
        assertFalse(stillWaiting.ended)

        val ended = stillWaiting.tracking.update(null, null, emptySet())
        assertTrue(ended.ended)
        assertFalse(ended.tracking.update(null, null, emptySet()).ended)
        val joined = ended.tracking.update(null, receipt, setOf(teamId))
        assertEquals(teamId, joined.joinedTeam)
        assertFalse(joined.ended)
    }
}
