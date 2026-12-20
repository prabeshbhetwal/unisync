package org.unisync.android.ui

import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.unisync.android.ui.screens.ShareDestination
import org.unisync.android.ui.screens.ShareDraftState
import org.unisync.android.ui.screens.ShareSheetLogic
import org.unisync.android.ui.screens.TeamRoster
import org.unisync.android.ui.screens.TeamRosterDevice
import org.unisync.android.ui.screens.TeamRosterMember
import org.unisync.android.ui.screens.TeamShareSelection

/**
 * PRO-86 Wave 2 — compact bottom share sheet: multi-team selection state, inline member
 * combos, whole-team toggle, and strict draft isolation between the Clipboard description,
 * the Circle note and the Teams message.
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class ShareSheetLogicTest {
    private val teamAId = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
    private val teamBId = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"
    private val selfUserId = "00000000000000000000000000000001"
    private val mayaUserId = "11111111111111111111111111111111"
    private val arjunUserId = "22222222222222222222222222222222"
    private val priyaUserId = "33333333333333333333333333333333"

    private fun member(id: String, name: String, devices: Int = 1) = TeamRosterMember(
        id = id,
        name = name,
        devices = (1..devices).map { TeamRosterDevice("$id-d$it", "$name's device $it", online = true) }
    )

    private val rosters = listOf(
        TeamRoster(teamAId, "Design Lab", listOf(member(selfUserId, "Me"), member(mayaUserId, "Maya"), member(arjunUserId, "Arjun"))),
        TeamRoster(teamBId, "Field Ops", listOf(member(selfUserId, "Me"), member(priyaUserId, "Priya")))
    )

    // ── Whole-team toggle ────────────────────────────────────────────────

    @Test
    fun `whole team toggle enters and clears explicit picks`() {
        val withPicks = TeamShareSelection(userIds = setOf(mayaUserId))
        val whole = ShareSheetLogic.toggleWholeTeam(withPicks)
        assertTrue(whole.allMembers)
        assertTrue(whole.userIds.isEmpty())
        val off = ShareSheetLogic.toggleWholeTeam(whole)
        assertFalse(off.allMembers)
        assertTrue(off.isEmpty)
    }

    @Test
    fun `toggling a member leaves whole-team mode`() {
        val whole = TeamShareSelection(allMembers = true)
        val explicit = ShareSheetLogic.toggleMember(whole, mayaUserId)
        assertFalse(explicit.allMembers)
        assertEquals(setOf(mayaUserId), explicit.userIds)
        assertTrue(ShareSheetLogic.toggleMember(explicit, mayaUserId).isEmpty)
    }

    // ── Multi-team combinations ──────────────────────────────────────────

    @Test
    fun `two simultaneous teams count distinct recipients and exclude self`() {
        val selections = mapOf(
            teamAId to TeamShareSelection(userIds = setOf(mayaUserId, arjunUserId)),
            teamBId to TeamShareSelection(userIds = setOf(priyaUserId))
        )
        assertEquals(3, ShareSheetLogic.recipientCount(selections, rosters, selfUserId))
    }

    @Test
    fun `whole team plus individual members of another team`() {
        val selections = mapOf(
            teamAId to TeamShareSelection(allMembers = true),
            teamBId to TeamShareSelection(userIds = setOf(priyaUserId))
        )
        // Team A whole team = Maya + Arjun (self excluded), Team B = Priya.
        assertEquals(3, ShareSheetLogic.recipientCount(selections, rosters, selfUserId))
    }

    @Test
    fun `same member in two teams counts once`() {
        val shared = listOf(
            TeamRoster(teamAId, "A", listOf(member(mayaUserId, "Maya"))),
            TeamRoster(teamBId, "B", listOf(member(mayaUserId, "Maya")))
        )
        val selections = mapOf(
            teamAId to TeamShareSelection(allMembers = true),
            teamBId to TeamShareSelection(userIds = setOf(mayaUserId))
        )
        assertEquals(1, ShareSheetLogic.recipientCount(selections, shared, selfUserId))
    }

    @Test
    fun `unknown teams and stale member ids are ignored`() {
        val selections = mapOf(
            "ffffffffffffffffffffffffffffffff" to TeamShareSelection(allMembers = true),
            teamAId to TeamShareSelection(userIds = setOf("99999999999999999999999999999999"))
        )
        assertEquals(0, ShareSheetLogic.recipientCount(selections, rosters, selfUserId))
    }

    // ── Validation & wire building ───────────────────────────────────────

    @Test
    fun `validation requires at least one non-empty target`() {
        assertNotNull(ShareSheetLogic.validateTargets(emptyMap()))
        assertNotNull(ShareSheetLogic.validateTargets(mapOf(teamAId to TeamShareSelection())))
        assertNull(ShareSheetLogic.validateTargets(mapOf(teamAId to TeamShareSelection(allMembers = true))))
    }

    @Test
    fun `validation caps targets at 32 teams`() {
        val selections = (1..33).associate {
            "%032x".format(it) to TeamShareSelection(allMembers = true)
        }
        assertNotNull(ShareSheetLogic.validateTargets(selections))
        assertNull(ShareSheetLogic.validateTargets(selections.entries.drop(1).associate { it.toPair() }))
    }

    @Test
    fun `team targets wire shape matches the FFI contract`() {
        val selections = mapOf(
            teamAId to TeamShareSelection(allMembers = true),
            teamBId to TeamShareSelection(userIds = setOf(priyaUserId)),
            "cccccccccccccccccccccccccccccccc" to TeamShareSelection() // empty → skipped
        )
        val targets = ShareSheetLogic.buildTeamTargets(selections)
        assertEquals(2, targets.length())
        val whole = targets.getJSONObject(0)
        assertEquals(teamAId, whole.getString("team_id"))
        assertTrue(whole.getBoolean("all_members"))
        val explicit = targets.getJSONObject(1)
        assertEquals(teamBId, explicit.getString("team_id"))
        assertFalse(explicit.has("all_members"))
        val users = explicit.getJSONArray("recipient_user_ids")
        assertEquals(1, users.length())
        assertEquals(priyaUserId, users.getString(0))
    }

    @Test
    fun `send request trims the team message and omits blank values`() {
        val selections = mapOf(teamAId to TeamShareSelection(allMembers = true))
        val versions = mapOf("clip-1" to "a".repeat(64), "clip-other" to "b".repeat(64))
        val args = ShareSheetLogic.buildSendMultiTeamRequest(
            selections, listOf("clip-1"), versions, "  hello team  ", undoDelaySecs = 10
        )
        assertEquals("hello team", args.getString("message"))
        assertEquals(10, args.getInt("undo_delay_secs"))
        val reviewVersions = args.getJSONObject("review_versions")
        assertEquals(1, reviewVersions.length()) // only the shared item
        assertEquals("a".repeat(64), reviewVersions.getString("clip-1"))

        val blank = ShareSheetLogic.buildSendMultiTeamRequest(
            selections, listOf("clip-1"), versions, "   ", undoDelaySecs = 0
        )
        assertFalse(blank.has("message"))
        assertFalse(blank.has("undo_delay_secs"))
    }

    @Test
    fun `setMetadata clears blank descriptions via explicit null`() {
        val clearing = ShareSheetLogic.buildSetMetadataRequest("item", "ticket", "   ")
        assertTrue(clearing.isNull("description"))
        val setting = ShareSheetLogic.buildSetMetadataRequest("item", "ticket", "  note  ")
        assertEquals("note", setting.getString("description"))
    }

    @Test
    fun `tag request trims and de-duplicates tags`() {
        val args = ShareSheetLogic.buildTagRequest("item", "ticket", listOf(" a ", "b", "a", "", "  "))
        val tags = args.getJSONArray("tags")
        assertEquals(2, tags.length())
        assertEquals("a", tags.getString(0))
        assertEquals("b", tags.getString(1))
    }

    // ── Submission parsing ───────────────────────────────────────────────

    @Test
    fun `parses pending submission with undo id`() {
        val submission = ShareSheetLogic.parseSubmission(
            JSONObject().put("state", "pending").put("undo_id", "undo-1")
        )
        assertTrue(submission.isPending)
        assertEquals("undo-1", submission.undoId)
    }

    @Test
    fun `parses complete submission with per-team results`() {
        val submission = ShareSheetLogic.parseSubmission(
            JSONObject()
                .put("state", "complete")
                .put(
                    "results",
                    org.json.JSONArray()
                        .put(JSONObject().put("team_id", teamAId).put("submitted", true))
                        .put(JSONObject().put("team_id", teamBId).put("submitted", false).put("error", "denied"))
                )
        )
        assertTrue(submission.isComplete)
        assertEquals(2, submission.results.size)
        assertEquals("Sent to 1 of 2 teams", ShareSheetLogic.completionSummary(submission))
    }

    @Test
    fun `cancelled and all-failed summaries are truthful`() {
        val cancelled = ShareSheetLogic.parseSubmission(JSONObject().put("state", "cancelled").put("undo_id", "u"))
        assertEquals("Team send cancelled", ShareSheetLogic.completionSummary(cancelled))
        val failed = ShareSheetLogic.parseSubmission(
            JSONObject().put("state", "complete").put(
                "results",
                org.json.JSONArray().put(JSONObject().put("submitted", false).put("error", "offline"))
            )
        )
        assertEquals("offline", ShareSheetLogic.completionSummary(failed))
    }

    // ── Strict draft isolation ───────────────────────────────────────────

    @Test
    fun `clipboard description, circle note and team message never leak into each other`() {
        val state = ShareDraftState()
        state.clipboardDescription = "private clipboard note"
        state.circleNote = "circle only note"
        state.teamMessage = "team announcement"

        // Switching destinations must not copy content between the three drafts.
        state.destination = ShareDestination.CIRCLE
        assertEquals("private clipboard note", state.clipboardDescription)
        assertEquals("circle only note", state.circleNote)
        state.destination = ShareDestination.TEAMS
        assertEquals("team announcement", state.teamMessage)
        assertEquals("private clipboard note", state.clipboardDescription)
        state.destination = ShareDestination.CLIPBOARD
        assertEquals("circle only note", state.circleNote)
        assertEquals("team announcement", state.teamMessage)

        // The wire builder reads ONLY the team message.
        val args = ShareSheetLogic.buildSendMultiTeamRequest(
            mapOf(teamAId to TeamShareSelection(allMembers = true)),
            listOf("clip-1"),
            emptyMap(),
            state.teamMessage,
            undoDelaySecs = 0
        )
        assertEquals("team announcement", args.getString("message"))
    }

    @Test
    fun `draft state team selection helpers compose`() {
        val state = ShareDraftState()
        state.toggleWholeTeam(teamAId)
        assertTrue(state.teamSelections[teamAId]?.allMembers == true)
        state.toggleTeamMember(teamAId, mayaUserId) // leaves whole-team, explicit pick
        assertEquals(TeamShareSelection(userIds = setOf(mayaUserId)), state.teamSelections[teamAId])
        state.toggleTeamMember(teamBId, priyaUserId) // second team simultaneously
        assertEquals(setOf(mayaUserId), state.teamSelections[teamAId]?.userIds)
        assertEquals(setOf(priyaUserId), state.teamSelections[teamBId]?.userIds)
        state.toggleTeamExpanded(teamAId)
        assertTrue(teamAId in state.expandedTeamIds)
        state.toggleTeamExpanded(teamAId)
        assertFalse(teamAId in state.expandedTeamIds)
    }

    @Test
    fun `circle device selection and select-all toggle`() {
        val state = ShareDraftState()
        state.toggleCircleDevice("dev-1")
        state.toggleCircleDevice("dev-2")
        assertEquals(setOf("dev-1", "dev-2"), state.circleDeviceIds)
        state.selectAllCircleDevices(listOf("dev-1", "dev-2", "dev-3"))
        assertEquals(setOf("dev-1", "dev-2", "dev-3"), state.circleDeviceIds)
        state.selectAllCircleDevices(listOf("dev-1", "dev-2", "dev-3")) // all selected → clears
        assertTrue(state.circleDeviceIds.isEmpty())
    }
}
