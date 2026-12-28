package org.unisync.android.ui

import android.os.Looper
import androidx.lifecycle.ViewModelProvider
import androidx.lifecycle.ViewModelStore
import org.json.JSONArray
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertSame
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import org.unisync.android.testClip
import org.unisync.android.ui.screens.InAppShare
import org.unisync.android.ui.screens.ShareSheetRepository
import org.unisync.android.ui.screens.TeamRoster
import org.unisync.android.ui.screens.TeamRosterDevice
import org.unisync.android.ui.screens.TeamRosterMember
import org.unisync.android.ui.screens.TeamShareReview
import org.unisync.android.ui.screens.WorkspaceTransport

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class InAppShareTest {
    private val clip = testClip("hello", id = "clip")

    private fun member(id: String) = TeamRosterMember(id, id, listOf(TeamRosterDevice("$id-phone", "Phone", online = true)))

    @Test
    fun theSheetAndASendUnderWayOutliveTheScreen() {
        // The activity keeps this store when it is recreated.
        val store = ViewModelStore()
        val calls = mutableListOf<String>()
        fun model() = ViewModelProvider(store, object : ViewModelProvider.Factory {
            @Suppress("UNCHECKED_CAST")
            override fun <T : androidx.lifecycle.ViewModel> create(modelClass: Class<T>): T =
                InAppShare(ShareSheetRepository(WorkspaceTransport { operation, _ ->
                    calls += operation
                    JSONObject().put("state", "complete")
                        .put("results", JSONArray().put(JSONObject().put("team_id", "team").put("submitted", true)))
                })) as T
        })[InAppShare::class.java]

        model().open(listOf(clip))
        val draft = checkNotNull(model().draft)
        draft.state.toggleWholeTeam("team")
        val review = TeamShareReview(
            listOf(TeamRoster("team", "Design Lab", listOf(member("me"), member("maya")))),
            "me", mapOf("clip" to "a".repeat(64)), emptyList(), emptySet()
        )
        draft.session.send(listOf("clip"), review, null)

        val recreated = model()
        assertSame(draft, recreated.draft)
        assertEquals(listOf("clip"), recreated.batch?.itemIds)

        repeat(200) {
            shadowOf(Looper.getMainLooper()).idle()
            if (recreated.finished == null) Thread.sleep(10)
        }
        assertEquals("Sent to 1 team", recreated.finished)
        assertEquals(listOf("dispatch.sendMultiTeam"), calls)
        assertNull(recreated.batch)
    }

    @Test
    fun closingEndsTheDraftAndOpeningStartsANewOne() {
        val share = InAppShare()
        share.open(listOf(clip))
        val first = checkNotNull(share.draft)
        first.state.teamMessage = "draft"
        share.close()
        assertNull(share.batch)
        share.open(listOf(clip))
        assertNotNull(share.batch)
        assertFalse(first === share.draft)
        assertTrue(checkNotNull(share.draft).state.teamMessage.isEmpty())
    }
}
