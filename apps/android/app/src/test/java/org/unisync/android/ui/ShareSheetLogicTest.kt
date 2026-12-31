package org.unisync.android.ui

import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.runBlocking
import org.json.JSONArray
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertThrows
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.unisync.android.nativebridge.PeerInfo
import org.robolectric.annotation.Config
import org.unisync.android.clipboard.CaptureResult
import org.unisync.android.clipboard.ClipboardCapture
import org.unisync.android.clipboard.ShareBatch
import org.unisync.android.clipboard.ShareCaptureDetails
import org.unisync.android.testClip
import org.unisync.android.ui.screens.InAppShare
import org.unisync.android.ui.screens.MultiTeamSubmission
import org.unisync.android.ui.screens.ShareDestination
import org.unisync.android.ui.screens.ShareDraftState
import org.unisync.android.ui.screens.ShareSheetLogic
import org.unisync.android.ui.screens.ShareSheetRepository
import org.unisync.android.ui.screens.TeamDispatchWireCodec
import org.unisync.android.ui.screens.TeamRoster
import org.unisync.android.ui.screens.TeamRosterDevice
import org.unisync.android.ui.screens.TeamRosterMember
import org.unisync.android.ui.screens.TeamShareReview
import org.unisync.android.ui.screens.TeamShareSelection
import org.unisync.android.ui.screens.TeamShareSession
import org.unisync.android.ui.screens.TeamSubmitResult
import org.unisync.android.ui.screens.WorkspaceTransport
import org.unisync.android.ui.screens.pollDeadline
import org.unisync.android.ui.screens.pollUntilDone

/**
 * PRO-86 Wave 2 — compact bottom share sheet: multi-team selection state, inline member
 * combos, whole-team toggle, and strict draft isolation between the Clipboard description,
 * the Circle note and the Teams message.
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class ShareSheetLogicTest {
    @Test
    fun inAppShareOpensOnDevicesAndKeepsAnActiveSend() {
        val share = InAppShare()
        val clip = testClip("Example")
        share.open(listOf(clip))
        val draft = checkNotNull(share.draft)
        assertEquals(ShareDestination.CIRCLE, draft.state.destination)
        draft.state.beginSend()
        share.close()
        assertEquals(draft, share.draft)
        assertEquals(listOf(clip.id), share.batch?.itemIds)
        draft.state.stop(null)
        draft.onDone("Sent to 1 device")
        assertNull(share.batch)
        assertEquals("Sent to 1 device", share.finished)
    }

    @Test
    fun savingShareTagsKeepsExistingTagsAndUsesTheMatchingTicket() = runBlocking {
        val calls = mutableListOf<JSONObject>()
        val repository = ShareSheetRepository(WorkspaceTransport { op, args ->
            assertEquals("share.tag", op)
            calls.add(args)
            JSONObject().put("updated", true)
        })
        val first = testClip("First").copy(id = "first", tags = listOf("source"))
        val second = testClip("Second").copy(id = "second")
        val batch = ShareBatch(listOf(
            ShareCaptureDetails(first, "one"),
            ShareCaptureDetails(second, "two")
        ))
        val state = ShareDraftState().apply { tagsText = "new, new" }
        repository.saveTags(batch, state)
        repository.saveTags(batch, state)
        repository.saveTags(ShareBatch(listOf(ShareCaptureDetails(first, null))), state)
        assertEquals(listOf("first", "second"), calls.map { it.getString("item_id") })
        assertEquals(listOf("one", "two"), calls.map { it.getString("ticket") })
        assertEquals("[\"source\",\"new\"]", calls.first().getJSONArray("tags").toString())
        assertEquals("[\"new\"]", calls.last().getJSONArray("tags").toString())
    }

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
            TeamRoster(teamAId, "A", listOf(member(selfUserId, "Me"), member(mayaUserId, "Maya"))),
            TeamRoster(teamBId, "B", listOf(member(selfUserId, "Me"), member(mayaUserId, "Maya")))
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
            mapOf("clip-1" to "f".repeat(64)),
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

    @Test
    fun `UTF-8 limits count bytes and reject oversize drafts without truncating`() {
        val exact = "🙂".repeat(1024)
        assertTrue(ShareSheetLogic.messageFits(exact))
        assertEquals(4096, ShareSheetLogic.messageBytes(exact))
        assertFalse(ShareSheetLogic.messageFits(exact + "a"))
        assertThrows(IllegalArgumentException::class.java) {
            ShareSheetLogic.buildSendMultiTeamRequest(
                mapOf(teamAId to TeamShareSelection(allMembers = true)),
                listOf("clip"), mapOf("clip" to "a".repeat(64)), exact + "é", 0
            )
        }
    }

    @Test
    fun `review requires every version, a verified identity and completed OCR`() {
        val clip = JSONObject().put("id", "clip").put("space_id", "personal")
        val data = JSONObject().put("spaces_enabled", true).put("clips", JSONArray().put(clip))
        val verdict = JSONObject().put("item_id", "clip").put("excluded_by_default", true)
            .put("findings", JSONArray().put(JSONObject().put("rule_id", "PersonalSpaceGuard")
                .put("layer", 6).put("label", "Personal Space")))
        val screen = JSONObject().put("verdicts", JSONArray().put(verdict))
        fun review() = ShareSheetLogic.review(
            listOf("clip"), TeamDispatchWireCodec.parseClipsResponse(data),
            TeamDispatchWireCodec.parseScreenResponse(screen), rosters
        )
        assertThrows(IllegalStateException::class.java) { review() }
        data.put("local_user_id", selfUserId)
        assertThrows(IllegalStateException::class.java) { review() }
        clip.put("review_version", "a".repeat(64))
        verdict.put("pending_ocr_advisory", true)
        assertThrows(IllegalStateException::class.java) { review() }
        verdict.put("pending_ocr_advisory", false)
        val ready = review()
        assertFalse(ready.validTargets(mapOf(teamAId to TeamShareSelection(userIds = setOf(selfUserId)))))
        assertTrue("This shares a Personal Space clip with a team." in ready.warnings)
        assertEquals(setOf("clip"), ready.overrideIds)
        val args = ShareSheetLogic.buildSendMultiTeamRequest(
            mapOf(teamAId to TeamShareSelection(allMembers = true)), listOf("clip"),
            ready.reviewVersions, "", 30, ready.overrideIds
        )
        assertEquals(900L, args.getLong("ttl_secs"))
        assertFalse(args.has("overridden_secret_item_ids"))
        assertEquals("clip", args.getJSONArray("team_targets").getJSONObject(0)
            .getJSONArray("overridden_secret_item_ids").getString(0))
    }

    @Test
    fun `clean personal clip has no Shield warnings when Spaces is disabled`() {
        val clip = JSONObject().put("id", "clip").put("space_id", "personal").put("review_version", "a".repeat(64))
        val clips = TeamDispatchWireCodec.parseClipsResponse(
            JSONObject().put("spaces_enabled", false).put("local_user_id", selfUserId)
                .put("clips", JSONArray().put(clip))
        )
        val screen = TeamDispatchWireCodec.parseScreenResponse(
            JSONObject().put("spaces_enabled", false)
                .put("verdicts", JSONArray().put(JSONObject().put("item_id", "clip")))
        )
        val review = ShareSheetLogic.review(listOf("clip"), clips, screen, rosters)
        assertTrue(review.warnings.isEmpty())
        assertTrue(review.overrideIds.isEmpty())

        val screenOnly = ShareSheetLogic.review(listOf("clip"), clips, screen.copy(spacesEnabled = true), rosters)
        assertEquals(listOf("This shares a Personal Space clip with a team."), screenOnly.warnings)
    }

    @Test
    fun `Undo racing submission stays busy while cancelled releases the draft`() {
        for (wireState in listOf("pending", "submitting")) {
            val draft = ShareDraftState()
            draft.teamMessage = "Keep me"
            draft.toggleWholeTeam(teamAId)
            draft.beginSend()
            draft.accept(MultiTeamSubmission("pending", "u", emptyList()))
            assertFalse(draft.accept(MultiTeamSubmission(wireState, "u", emptyList()), fromUndo = true))
            assertTrue(draft.busy)
            assertTrue(draft.undoClosed)
            assertEquals("u", draft.pendingUndoId)
            assertNull(draft.error)
            assertFalse(draft.accept(MultiTeamSubmission("cancelled", "u", emptyList())))
            assertNull(draft.error)
            assertEquals("Team send cancelled", draft.notice)
            assertNull(draft.pendingUndoId)
            assertFalse(draft.busy)
            assertEquals("Keep me", draft.teamMessage)
            assertTrue(draft.teamSelections.getValue(teamAId).allMembers)
            draft.beginSend()
            assertNull(draft.notice)
        }
    }

    @Test
    fun `terminal Undo keeps only failed team members selected for retry`() {
        val draft = ShareDraftState()
        draft.toggleWholeTeam(teamAId)
        draft.toggleTeamMember(teamBId, priyaUserId)
        draft.accept(MultiTeamSubmission("pending", "u", emptyList()))
        val mixed = MultiTeamSubmission("complete", null, listOf(
            TeamSubmitResult(teamAId, true, null), TeamSubmitResult(teamBId, false, "Offline")
        ))
        assertFalse(draft.accept(mixed, fromUndo = true))
        assertFalse(draft.busy)
        assertNull(draft.pendingUndoId)
        assertEquals("Offline", draft.teamResults.last().error)
        assertEquals(mapOf(teamBId to TeamShareSelection(userIds = setOf(priyaUserId))), draft.teamSelections)
        draft.beginSend()
        assertTrue(draft.accept(MultiTeamSubmission("complete", null, listOf(TeamSubmitResult(teamBId, true, null)))))
        assertTrue(draft.teamSelections.isEmpty())
    }

    @Test
    fun `30 second undo window survives transient polling errors and submitting`() = runBlocking {
        var elapsed = 0L
        var polls = 0
        val states = mutableListOf<String>()
        val deadline = pollDeadline(elapsed, 30)
        assertEquals(60_000L, deadline)
        pollUntilDone(
            deadline,
            query = {
                polls++
                if (polls % 7 == 0) error("Transient")
                when {
                    elapsed < 30_000L -> MultiTeamSubmission("pending", "u", emptyList())
                    elapsed < 32_000L -> MultiTeamSubmission("submitting", "u", emptyList())
                    else -> MultiTeamSubmission("complete", null, listOf(TeamSubmitResult(teamAId, true, null)))
                }
            },
            now = { elapsed },
            waitForPoll = { elapsed += 400L }
        ) { states.add(it.state) }
        assertTrue(polls > 40)
        assertTrue("submitting" in states)
        assertEquals("complete", states.last())
    }

    @Test
    fun `polling surfaces a deadline or the fifth consecutive error`() = runBlocking {
        var failures = 0
        val exhausted = runCatching {
            pollUntilDone(60_000L, query = { failures++; error("Offline") }, now = { 0L }, waitForPoll = {}) {}
        }
        assertEquals(5, failures)
        assertTrue(exhausted.isFailure)
        val expired = runCatching {
            pollUntilDone(10L, query = { error("unexpected query") }, now = { 10L }, waitForPoll = {}) {}
        }
        assertTrue(expired.exceptionOrNull()?.message.orEmpty().contains("timed out"))
    }

    @Test
    fun `multi-item share keeps capture order and tickets across Teams and Circle despite a missed ack`() = runBlocking {
        fun response(id: String, suppressed: Boolean = false, ticket: String = "ticket-$id") = JSONObject().put("ok", true)
            .put("data", JSONObject().put("id", id).put("primary_type", "Text")
                .put("capture_ticket", ticket).put("suppressed", suppressed))
        val batch = checkNotNull(ClipboardCapture.engineResult(listOf(
            response("b", ticket = "expired"), response("hidden", suppressed = true), response("a"), response("b")
        ), recordShare = true).details)
        val request = ShareSheetLogic.buildSendMultiTeamRequest(
            mapOf(teamAId to TeamShareSelection(allMembers = true)), batch.itemIds,
            mapOf("b" to "v1", "a" to "v2"), "", 0
        )
        assertEquals(JSONArray(listOf("b", "a")).toString(), request.getJSONArray("item_ids").toString())

        val calls = mutableListOf<String>()
        val repository = ShareSheetRepository(WorkspaceTransport { operation, args ->
            val id = args.getString("item_id")
            when (operation) {
                "share.setMetadata" -> {
                    calls += "$id:" + args.getString("ticket")
                    JSONObject().put("updated", true)
                }
                "workspace.sync" -> {
                    calls += "$id:" + args.getString("device_id")
                    JSONObject().put("acknowledged", calls.size != 3)
                }
                else -> error("Unexpected operation")
            }
        })
        val peers = listOf("one", "two").map { PeerInfo(it, it, "Android", false, true, null) }
        val result = repository.sendCircle(RuntimeEnvironment.getApplication(), batch, peers, "note")
        assertEquals(listOf("b:ticket-b", "a:ticket-a", "b:one", "a:one", "b:two", "a:two"), calls)
        assertEquals("Confirmed 3 of 4 clip deliveries", result.message)
        assertEquals(setOf("b"), result.unacknowledgedText)
    }

    @Test
    fun `generic share never submits a partial batch or a later OTP`() {
        fun capture(second: JSONObject) = ClipboardCapture.engineResult(
            listOf(
                JSONObject().put("ok", true).put("data", JSONObject().put("id", "first")),
                JSONObject().put("ok", true).put("data", second)
            ),
            recordShare = true
        )
        for (badId in listOf(null, JSONObject.NULL, " ", "null", 123)) {
            val malformed = capture(JSONObject().put("id", badId))
            assertEquals(CaptureResult.FAILED, malformed.result)
            assertNull(malformed.details)
        }
        val suppressed = capture(JSONObject().put("suppressed", true))
        assertEquals(listOf("first"), suppressed.details?.itemIds)
        val otp = capture(JSONObject().put("id", "second").put("otp_info", JSONObject().put("code", "654321")))
        assertEquals(CaptureResult.CAPTURED, otp.result)
        assertNull(otp.details)
    }

    @Test
    fun `capture details keep their own attachment and ignore null tickets`() {
        fun details(id: String, ticket: Any) = ClipboardCapture.engineResult(listOf(
            JSONObject().put("ok", true).put("data", JSONObject()
                .put("id", id).put("primary_type", "Image").put("capture_ticket", ticket))
        ), recordShare = true).details?.records?.single()
        val first = checkNotNull(details("item-a", "ticket-a"))
        val second = checkNotNull(details("item-b", "ticket-b"))
        assertEquals("item-a", first.item.id)
        assertTrue(first.item.isAttachment)
        assertEquals("ticket-a", first.ticket)
        assertEquals("ticket-b", second.ticket)
        assertNull(details("item-c", JSONObject.NULL)?.ticket)
        assertNull(details("item-d", "null")?.ticket)
    }

    @Test
    fun `Shield approval cannot be reused for a different set of teams`() = runBlocking {
        var calls = 0
        val repository = ShareSheetRepository(WorkspaceTransport { operation, args ->
            calls++
            assertEquals("dispatch.sendMultiTeam", operation)
            assertEquals(2, args.getJSONArray("team_targets").length())
            JSONObject().put("state", "complete").put("results", JSONArray()
                .put(JSONObject().put("team_id", teamAId).put("submitted", false).put("error", "Denied"))
                .put(JSONObject().put("team_id", teamBId).put("submitted", false).put("error", "Offline")))
        })
        val review = TeamShareReview(
            rosters, selfUserId, mapOf("clip" to "a".repeat(64)), listOf("Personal Space"), setOf("clip")
        )
        val draft = ShareDraftState()
        draft.toggleWholeTeam(teamAId)
        val approved = draft.teamSelections
        draft.toggleWholeTeam(teamBId)
        coroutineScope {
            val session = TeamShareSession(this, repository, draft) { error("Failed sends must stay open") }
            session.send(listOf("clip"), review, approved)
            assertFalse(draft.busy)
            assertNotNull(draft.error)
            assertEquals(0, calls)
            session.send(listOf("clip"), review, draft.teamSelections)
        }
        assertEquals(1, calls)
        assertFalse(draft.busy)
        assertEquals(setOf(teamAId, teamBId), draft.teamSelections.keys)
        assertEquals(listOf("Denied", "Offline"), draft.teamResults.map { it.error })
    }

    @Test
    fun `a whole team send names only the members shown when Send was pressed`() = runBlocking {
        val shown = mapOf(teamAId to TeamShareSelection(allMembers = true))
        val grown = rosters.map { if (it.id == teamAId) it.copy(members = it.members + member(priyaUserId, "Priya")) else it }
        val sent = mutableListOf<JSONObject>()
        val repository = ShareSheetRepository(WorkspaceTransport { _, args ->
            sent += args.getJSONArray("team_targets").getJSONObject(0)
            JSONObject().put("state", "complete").put("results", JSONArray()
                .put(JSONObject().put("team_id", teamAId).put("submitted", true)))
        })
        fun review(members: List<TeamRoster>) =
            TeamShareReview(members, selfUserId, mapOf("clip" to "a".repeat(64)), emptyList(), emptySet())
        suspend fun send(selections: Map<String, TeamShareSelection>, members: List<TeamRoster>) = coroutineScope {
            val draft = ShareDraftState().apply { teamSelections = selections }
            TeamShareSession(this, repository, draft) {}.send(listOf("clip"), review(members), null)
        }

        // Pressed with two recipients on screen; a third joined before the saved clip was checked.
        send(ShareSheetLogic.explicitTargets(shown, rosters, selfUserId), grown)
        send(shown, rosters)
        assertEquals(2, sent.size)
        sent.forEach { target ->
            assertFalse(target.has("all_members"))
            assertEquals(JSONArray(listOf(arjunUserId, mayaUserId).sorted()).toString(),
                target.getJSONArray("recipient_user_ids").toString())
        }
    }

    @Test
    fun `whole team leaves out members without a device`() {
        val team = TeamRoster(teamAId, "Design Lab",
            listOf(member(selfUserId, "Me"), member(mayaUserId, "Maya"), member(arjunUserId, "Arjun", devices = 0)))
        val shown = mapOf(teamAId to TeamShareSelection(allMembers = true))
        assertEquals(1, ShareSheetLogic.recipientCount(shown, listOf(team), selfUserId))
        assertEquals(setOf(mayaUserId),
            ShareSheetLogic.explicitTargets(shown, listOf(team), selfUserId).getValue(teamAId).userIds)
        val picked = mapOf(teamAId to TeamShareSelection(userIds = setOf(mayaUserId, arjunUserId)))
        assertEquals(1, ShareSheetLogic.recipientCount(picked, listOf(team), selfUserId))
        assertFalse(reviewOf(team).validTargets(picked))
        assertTrue(reviewOf(team).validTargets(shown))
    }

    @Test
    fun `a team where nobody has a device can't be sent to`() {
        val team = TeamRoster(teamAId, "Design Lab", listOf(member(selfUserId, "Me"), member(mayaUserId, "Maya", devices = 0)))
        for (selection in listOf(TeamShareSelection(allMembers = true), TeamShareSelection(userIds = setOf(mayaUserId)))) {
            val selections = mapOf(teamAId to selection)
            assertTrue(ShareSheetLogic.receivers(team, selfUserId).isEmpty())
            assertEquals(0, ShareSheetLogic.recipientCount(selections, listOf(team), selfUserId))
            assertTrue(ShareSheetLogic.explicitTargets(selections, listOf(team), selfUserId).getValue(teamAId).isEmpty)
            assertFalse(reviewOf(team).validTargets(selections))
        }
    }

    private fun reviewOf(team: TeamRoster) =
        TeamShareReview(listOf(team), selfUserId, mapOf("clip" to "a".repeat(64)), emptyList(), emptySet())

    @Test
    fun `unavailable identity and self-only teams have no recipients`() {
        val selected = mapOf(teamAId to TeamShareSelection(allMembers = true))
        assertEquals(0, ShareSheetLogic.recipientCount(selected, rosters, null))
        val me = TeamRoster(teamAId, "Me", listOf(member(selfUserId, "Me")))
        assertEquals(0, ShareSheetLogic.recipientCount(selected, listOf(me), selfUserId))
    }
}
