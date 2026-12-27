package org.unisync.android.ui

import android.os.Looper
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.runBlocking
import org.json.JSONArray
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNotSame
import org.junit.Assert.assertNull
import org.junit.Assert.assertSame
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import org.unisync.android.ui.screens.CancelDispatchResult
import org.unisync.android.ui.screens.DispatchWireState
import org.unisync.android.ui.screens.TeamDispatchController
import org.unisync.android.ui.screens.TeamDispatchHolder
import org.unisync.android.ui.screens.TeamDispatchRepository
import org.unisync.android.ui.screens.WorkspaceTransport
import org.unisync.android.ui.screens.cancelMessage

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class TeamDispatchDraftTest {
    @Test
    fun failedReloadKeepsTheDraftAndSaysWhatFailed() = runBlocking {
        var offline = false
        val controller = TeamDispatchController(TeamDispatchRepository(WorkspaceTransport { op, _ ->
            if (offline) error("Vault is busy")
            when (op) {
                "teams.list" -> JSONObject().put("teams", JSONArray())
                "dispatch.clips" -> JSONObject()
                    .put("local_user_id", "30000000-0000-4000-8000-000000000001")
                    .put("local_device_id", "30000000-0000-4000-8000-000000000002")
                    .put("clips", JSONArray())
                else -> JSONObject()
            }
        }))
        controller.loadInitial(emptyList())
        assertNull(controller.state.loadError)
        controller.updateState { it.copy(sendNote = "Synthetic note", selectedSendClipIds = setOf("clip-1")) }

        offline = true
        controller.loadInitial(emptyList())

        assertNotNull(controller.state.loadError)
        assertEquals("Synthetic note", controller.state.sendNote)
        assertEquals(setOf("clip-1"), controller.state.selectedSendClipIds)
    }

    @Test
    fun draftSurvivesRotationAndOtherClipsStartANewOne() {
        val holder = TeamDispatchHolder()
        val first = holder.controllerFor(listOf("clip-1"))
        first.updateState { it.copy(sendNote = "Synthetic note") }
        holder.screenLeft()
        assertSame(first, holder.controllerFor(listOf("clip-1")))
        assertNotSame(first, holder.controllerFor(listOf("clip-2")))
        assertNull(holder.controllerFor(listOf("clip-2")).lastSent)
    }

    @Test
    fun aConfirmedSendOutlivesTheScreenAndBlocksASecondOne() {
        val holder = TeamDispatchHolder()
        val controller = holder.controllerFor(listOf("clip-1"))
        val answer = CompletableDeferred<Unit>()
        var finished = 0
        holder.send { answer.await(); finished++ }
        holder.send { finished += 10 }
        holder.screenLeft()
        assertTrue(holder.sending)
        assertSame(controller, holder.controllerFor(listOf("clip-1")))

        answer.complete(Unit)
        shadowOf(Looper.getMainLooper()).idle()
        assertFalse(holder.sending)
        assertEquals(1, finished)
    }

    @Test
    fun cancelReportsWhatTheOtherDeviceDid() {
        fun result(cancelled: Boolean, state: DispatchWireState) =
            CancelDispatchResult("dispatch-1", cancelled, state, null, 0L)

        val stopped = cancelMessage(result(true, DispatchWireState.CANCELLED), "Synthetic Phone")
        assertTrue(stopped.first)
        val delivered = cancelMessage(result(false, DispatchWireState.ACCEPTED_VERIFIED), "Synthetic Phone")
        assertFalse(delivered.first)
        assertEquals("Already delivered to Synthetic Phone", delivered.second)
    }
}
