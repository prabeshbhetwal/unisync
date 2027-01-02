package org.unisync.android.ui

import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.async
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withTimeout
import org.json.JSONArray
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
import org.unisync.android.ui.screens.EARLIER_SEND_UNKNOWN
import org.unisync.android.ui.screens.SEND_POSSIBLY_FOUND
import org.unisync.android.ui.screens.SEND_UNCONFIRMED
import org.unisync.android.ui.screens.ClipAvailability
import org.unisync.android.ui.screens.ClipOcrStatus
import org.unisync.android.ui.screens.DispatchHistoryDirection
import org.unisync.android.ui.screens.DispatchMode
import org.unisync.android.ui.screens.DispatchSection
import org.unisync.android.ui.screens.DispatchShieldPolicy
import org.unisync.android.ui.screens.DispatchTargetSpace
import org.unisync.android.ui.screens.DispatchTtlPreset
import org.unisync.android.ui.screens.DispatchWireState
import org.unisync.android.ui.screens.TeamDispatchController
import org.unisync.android.ui.screens.TeamDispatchLogic
import org.unisync.android.ui.screens.TeamDispatchRepository
import org.unisync.android.ui.screens.TeamDispatchWireCodec
import org.unisync.android.ui.screens.TeamSendScope
import org.unisync.android.ui.screens.WorkspaceTransport

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class TeamDispatchLogicTest {
    private val teamAId = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
    private val teamBId = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"
    private val selfUserId = "00000000000000000000000000000001"
    private val selfDeviceId = "00000000000000000000000000000010"
    private val mayaUserId = "11111111111111111111111111111111"
    private val mayaLaptopId = "11111111111111111111111111111112"
    private val mayaPhoneId = "11111111111111111111111111111113"
    private val arjunUserId = "22222222222222222222222222222222"
    private val arjunDeskId = "22222222222222222222222222222223"

    private val clipCleanId = "00000000-0000-4000-8000-000000000001"
    private val clipSecretId = "00000000-0000-4000-8000-000000000002"
    private val clipPersonalId = "00000000-0000-4000-8000-000000000003"
    private val clipOfflineId = "00000000-0000-4000-8000-000000000004"
    private val clipMissingId = "00000000-0000-4000-8000-000000000099"
    private val batchId1 = "10000000-0000-4000-8000-000000000001"
    private val batchIdRetry = "10000000-0000-4000-8000-000000000002"
    private val dispatchMayaId = "20000000-0000-4000-8000-000000000001"
    private val dispatchArjunId = "20000000-0000-4000-8000-000000000002"

    private fun syntheticTeamsJson(): JSONObject = JSONObject().put(
        "teams",
        JSONArray()
            .put(
                JSONObject()
                    .put("id", teamAId)
                    .put("name", "Design Lab")
                    .put(
                        "members",
                        JSONArray()
                            .put(
                                JSONObject()
                                    .put("id", selfUserId)
                                    .put("name", "Local User")
                                    .put(
                                        "devices",
                                        JSONArray().put(
                                            JSONObject()
                                                .put("id", selfDeviceId)
                                                .put("name", "Test Phone")
                                                .put("online", true)
                                        )
                                    )
                            )
                            .put(
                                JSONObject()
                                    .put("id", mayaUserId)
                                    .put("name", "Maya Lin")
                                    .put(
                                        "devices",
                                        JSONArray()
                                            .put(
                                                JSONObject()
                                                    .put("id", mayaLaptopId)
                                                    .put("name", "Maya Laptop")
                                                    .put("online", true)
                                            )
                                            .put(
                                                JSONObject()
                                                    .put("id", mayaPhoneId)
                                                    .put("name", "Maya Phone")
                                                    .put("online", false)
                                            )
                                    )
                            )
                            .put(
                                JSONObject()
                                    .put("id", arjunUserId)
                                    .put("name", "Arjun Rao")
                                    .put(
                                        "devices",
                                        JSONArray().put(
                                            JSONObject()
                                                .put("id", arjunDeskId)
                                                .put("name", "Arjun Workstation")
                                                .put("online", false)
                                        )
                                    )
                            )
                    )
            )
            .put(
                JSONObject()
                    .put("id", teamBId)
                    .put("name", "Release Ops")
                    .put("members", JSONArray())
            )
    )

    private fun clipJson(
        id: String,
        primaryType: String = "Text",
        preview: String = "Synthetic release note",
        spaceId: String = "work",
        availability: String = "local_cached",
        ocrStatus: String = "not_applicable",
        isCode: Boolean = false,
        fileName: String? = null
    ): JSONObject = JSONObject().apply {
        put("id", id)
        put("review_version", id.takeLast(1).repeat(64))
        put("primary_type", primaryType)
        put("preview_text", preview)
        put("file_name", fileName ?: JSONObject.NULL)
        put("url_title", JSONObject.NULL)
        put("is_code_snippet", isCode)
        put("code_language", if (isCode) "kotlin" else JSONObject.NULL)
        put("color_hex", JSONObject.NULL)
        put("is_otp", false)
        put("otp_service", JSONObject.NULL)
        put("origin_device_id", selfDeviceId)
        put("origin_device_name", "Test Phone")
        put("total_size_bytes", 512L)
        put("created_ms", 1_700_000_000_000L)
        put("updated_ms", 1_700_000_010_000L)
        put("space_id", spaceId)
        put("blob_cached", availability == "local_cached")
        put("availability", availability)
        put("ocr_status", ocrStatus)
        put("is_pinned", false)
        put("source_app_name", "SyntheticApp")
    }

    @Test
    fun hiddenCodesStayOutOfClipTitles() {
        val json = clipJson(clipCleanId, preview = "482913").put("is_otp", true).put("otp_service", "Example")
        val clip = TeamDispatchWireCodec.parseClipsResponse(JSONObject().put("clips", JSONArray().put(json))).clips.single()

        assertEquals("Example · code hidden", TeamDispatchLogic.clipTitle(clip, maskCodes = true))
        assertEquals("Example · 482913", TeamDispatchLogic.clipTitle(clip, maskCodes = false))
        assertEquals("Verification code hidden", TeamDispatchLogic.clipTitle(clip.copy(otpService = null), maskCodes = true))
    }

    private fun syntheticScreenJson(
        includeSecret: Boolean = true,
        includePersonal: Boolean = false,
        targetSpace: String = "work"
    ): JSONObject {
        val verdicts = JSONArray().put(
            JSONObject()
                .put("item_id", clipCleanId)
                .put("excluded_by_default", false)
                .put("pending_ocr_advisory", false)
                .put("recommended_ttl_secs", JSONObject.NULL)
                .put("findings", JSONArray())
        )
        var excluded = 0
        if (includeSecret) {
            excluded += 1
            verdicts.put(
                JSONObject()
                    .put("item_id", clipSecretId)
                    .put("excluded_by_default", true)
                    .put("pending_ocr_advisory", false)
                    .put("recommended_ttl_secs", 900)
                    .put(
                        "findings",
                        JSONArray().put(
                            JSONObject()
                                .put("item_id", clipSecretId)
                                .put("rule_id", "SecretCredential")
                                .put("layer", 3)
                                .put("severity", "block")
                                .put("label", "API Token")
                                .put("reason", "Synthetic token pattern matched")
                                .put("masked_preview", "tok_••••1234")
                                .put("overridable", true)
                        )
                    )
            )
        }
        if (includePersonal) {
            val blocked = targetSpace == "work"
            if (blocked) excluded += 1
            verdicts.put(
                JSONObject()
                    .put("item_id", clipPersonalId)
                    .put("excluded_by_default", blocked)
                    .put("pending_ocr_advisory", false)
                    .put("recommended_ttl_secs", if (blocked) 900 else JSONObject.NULL)
                    .put(
                        "findings",
                        if (blocked) {
                            JSONArray().put(
                                JSONObject()
                                    .put("item_id", clipPersonalId)
                                    .put("rule_id", "PersonalSpaceGuard")
                                    .put("layer", 6)
                                    .put("severity", "block")
                                    .put("label", "Personal Space")
                                    .put("reason", "Personal space clip crossing into Work team")
                                    .put("masked_preview", "Personal note")
                                    .put("overridable", true)
                            )
                        } else {
                            JSONArray()
                        }
                    )
            )
        }
        return JSONObject()
            .put("spaces_enabled", true)
            .put("clean_count", verdicts.length() - excluded)
            .put("excluded_count", excluded)
            .put("pending_ocr_count", 0)
            .put("recommended_override_ttl_secs", 900)
            .put("verdicts", verdicts)
    }

    private fun syntheticBatchReceiptJson(
        batchId: String = batchId1,
        mayaState: String = "AwaitingConsent",
        arjunState: String = "QueuedOffline",
        ttlSecs: Long = 14_400L,
        excludedIds: List<String> = emptyList(),
        mayaError: String? = null,
        mayaBlake3: String? = null
    ): JSONObject = JSONObject()
        .put("batch_id", batchId)
        .put("team_circle_id", teamAId)
        .put("team_circle_name", "Design Lab")
        .put("created_at_ms", 1_700_000_050_000L)
        .put("ttl_secs", ttlSecs)
        .put("active_devices", listOf(mayaState, arjunState).count { !DispatchWireState.fromWire(it).isTerminal })
        .put("total_devices", 2)
        .put("progress_percent", 20)
        .put("excluded_item_ids", JSONArray(excludedIds))
        .put(
            "device_receipts",
            JSONArray()
                .put(
                    JSONObject()
                        .put("dispatch_id", dispatchMayaId)
                        .put("recipient_user_id", mayaUserId)
                        .put("recipient_user_name", "Maya Lin")
                        .put("recipient_initials", "ML")
                        .put("recipient_device_id", mayaLaptopId)
                        .put("recipient_device_name", "Maya Laptop")
                        .put("recipient_platform", "macOS")
                        .put("item_count", 1)
                        .put("accepted_item_count", if (mayaState == "AcceptedVerified") 1 else 0)
                        .put("total_bytes", 512L)
                        .put("transferred_bytes", if (mayaState == "AcceptedVerified") 512L else 0L)
                        .put("state", mayaState)
                        .put("cancellable", DispatchWireState.fromWire(mayaState).isCancellable)
                        .put("retryable", DispatchWireState.fromWire(mayaState).isRetryable)
                        .put("blake3_receipt", mayaBlake3 ?: JSONObject.NULL)
                        .put("error", mayaError ?: JSONObject.NULL)
                        .put("updated_at_ms", 1_700_000_060_000L)
                )
                .put(
                    JSONObject()
                        .put("dispatch_id", dispatchArjunId)
                        .put("recipient_user_id", arjunUserId)
                        .put("recipient_user_name", "Arjun Rao")
                        .put("recipient_initials", "AR")
                        .put("recipient_device_id", arjunDeskId)
                        .put("recipient_device_name", "Arjun Workstation")
                        .put("recipient_platform", "Windows")
                        .put("item_count", 1)
                        .put("accepted_item_count", 0)
                        .put("total_bytes", 512L)
                        .put("transferred_bytes", 0L)
                        .put("state", arjunState)
                        .put("cancellable", DispatchWireState.fromWire(arjunState).isCancellable)
                        .put("retryable", DispatchWireState.fromWire(arjunState).isRetryable)
                        .put("blake3_receipt", JSONObject.NULL)
                        .put("error", JSONObject.NULL)
                        .put("updated_at_ms", 1_700_000_060_000L)
                )
        )

    @Test
    fun parsesTeamsListAndRetainsOnlyExplicitEligibleDevices() {
        val teams = TeamDispatchWireCodec.parseTeamsList(syntheticTeamsJson())
        assertEquals(2, teams.size)
        assertEquals(teamAId, teams[0].id)
        assertEquals("DL", teams[0].monogram)

        val recipients = TeamDispatchLogic.nonSelfMembers(teams[0], selfUserId)
        assertTrue(TeamDispatchLogic.nonSelfMembers(teams[0], null).isEmpty())
        assertEquals(listOf(mayaUserId, arjunUserId), recipients.map { it.id })

        assertTrue(TeamDispatchLogic.retainSelectedDevices(recipients, emptyMap()).isEmpty())
        assertEquals(
            mapOf(mayaUserId to setOf(mayaPhoneId)),
            TeamDispatchLogic.retainSelectedDevices(
                recipients,
                mapOf(mayaUserId to setOf(mayaPhoneId, arjunDeskId), selfUserId to setOf(selfDeviceId))
            )
        )
    }

    @Test
    fun initialIdsMergeResolvesOutOfPageClipsAndSurfacesMissingIds() = runBlocking {
        val calls = mutableListOf<Pair<String, JSONObject>>()
        val transport = WorkspaceTransport { op, args ->
            calls.add(op to args)
            when (op) {
                "teams.list" -> syntheticTeamsJson()
                "dispatch.clips" -> {
                    if (args.has("ids")) {
                        JSONObject()
                            .put("spaces_enabled", true)
                            .put("local_user_id", selfUserId)
                            .put("local_device_id", selfDeviceId)
                            .put("missing_ids", JSONArray(listOf(clipMissingId)))
                            .put("clips", JSONArray().put(clipJson(clipPersonalId, spaceId = "personal")))
                    } else {
                        JSONObject()
                            .put("spaces_enabled", true)
                            .put("local_user_id", selfUserId)
                            .put("local_device_id", selfDeviceId)
                            .put("missing_ids", JSONArray())
                            .put(
                                "clips",
                                JSONArray()
                                    .put(clipJson(clipCleanId))
                                    .put(clipJson(clipOfflineId, availability = "remote_offline"))
                            )
                    }
                }
                "dispatch.screen" -> syntheticScreenJson(includeSecret = false, includePersonal = true)
                "dispatch.receipts" -> JSONObject().put("batches", JSONArray())
                "dispatch.history" -> JSONObject().put("dispatches", JSONArray())
                else -> error("Unexpected op $op")
            }
        }

        val controller = TeamDispatchController(TeamDispatchRepository(transport))
        controller.loadInitial(listOf(clipPersonalId, clipCleanId, clipMissingId), preferredTeamId = teamAId)

        val st = controller.state
        assertFalse(st.loading)
        assertNull(st.loadError)
        assertEquals(listOf(clipMissingId), st.missingInitialIds)
        assertEquals(setOf(clipPersonalId, clipCleanId), st.selectedSendClipIds)
        assertEquals(DispatchMode.SPLIT_ROUTE, st.mode)
        assertEquals(listOf(clipPersonalId, clipCleanId, clipOfflineId), st.clips.map { it.id })
        assertEquals(ClipAvailability.REMOTE_OFFLINE, st.clips.last().availability)

        // Verify dispatch.screen NEVER received missing or remote_offline IDs.
        val screenCall = calls.first { it.first == "dispatch.screen" }.second
        val screened = screenCall.getJSONArray("item_ids")
        assertEquals(2, screened.length())
        assertEquals(clipPersonalId, screened.getString(0))
        assertEquals(clipCleanId, screened.getString(1))
    }

    @Test
    fun shieldPoliciesTwoStepOverrideAndTtlCapMatchContract() = runBlocking {
        val sentRequests = mutableListOf<Pair<String, JSONObject>>()
        val transport = WorkspaceTransport { op, args ->
            sentRequests.add(op to args)
            when (op) {
                "teams.list" -> syntheticTeamsJson()
                "dispatch.clips" -> JSONObject()
                    .put("spaces_enabled", true)
                    .put("local_user_id", selfUserId)
                    .put("local_device_id", selfDeviceId)
                    .put("missing_ids", JSONArray())
                    .put(
                        "clips",
                        JSONArray()
                            .put(clipJson(clipCleanId))
                            .put(clipJson(clipSecretId, preview = "synthetic_secret_token"))
                    )
                "dispatch.screen" -> syntheticScreenJson(includeSecret = true)
                "dispatch.send" -> syntheticBatchReceiptJson(ttlSecs = args.optLong("ttl_secs", 900L))
                "dispatch.receipts" -> JSONObject().put("batches", JSONArray())
                "dispatch.history" -> JSONObject().put("dispatches", JSONArray())
                else -> error("Unexpected op $op")
            }
        }

        val controller = TeamDispatchController(TeamDispatchRepository(transport))
        controller.loadInitial(listOf(clipCleanId, clipSecretId), preferredTeamId = teamAId)
        controller.switchMode(DispatchMode.TEAM_SEND)
        controller.toggleMemberDevice(mayaUserId, mayaLaptopId)
        controller.updateState { it.copy(ttlSecs = DispatchTtlPreset.PERSISTENT.secs) }

        // Blocked under default allow_override before 2-step confirmation.
        val blockedAttempt = controller.submitTeamSend()
        assertTrue(blockedAttempt.isFailure)
        assertTrue(sentRequests.none { it.first == "dispatch.send" })

        // First tap arms confirmation only.
        assertFalse(controller.tapShieldOverride(clipSecretId))
        assertEquals(clipSecretId, controller.state.confirmOverrideClipId)
        assertTrue(controller.state.overriddenClipIds.isEmpty())

        // Second tap confirms override and forces TTL to 900s (never Persistent 0!).
        assertTrue(controller.tapShieldOverride(clipSecretId))
        assertEquals(setOf(clipSecretId), controller.state.overriddenClipIds)
        assertEquals(DispatchTtlPreset.PERSISTENT.secs, controller.state.ttlSecs)
        assertEquals(900L, controller.state.validateTeamSend().effectiveTtlSecs)

        // Switching to STRICT clears overrides and blocks send.
        controller.setShieldPolicy(DispatchShieldPolicy.STRICT)
        assertTrue(controller.state.overriddenClipIds.isEmpty())
        assertTrue(controller.submitTeamSend().isFailure)

        // Switching to EXCLUDE_BLOCKED drops blocked item and sends clean item only.
        controller.setShieldPolicy(DispatchShieldPolicy.EXCLUDE_BLOCKED)
        val dropResult = controller.submitTeamSend()
        assertTrue(dropResult.isSuccess)
        val sendArgs = sentRequests.last { it.first == "dispatch.send" }.second
        assertEquals("exclude_blocked", sendArgs.getString("shield_policy"))
        assertEquals("work", sendArgs.getString("target_space"))
        assertEquals(1, sendArgs.getJSONArray("item_ids").length())
        assertEquals(clipCleanId, sendArgs.getJSONArray("item_ids").getString(0))
        val versions = sendArgs.getJSONObject("review_versions")
        assertEquals(1, versions.length())
        assertEquals("1".repeat(64), versions.getString(clipCleanId))
        assertFalse(sendArgs.has("overridden_secret_item_ids"))
    }

    @Test
    fun teamSendIndividualDeviceRoutingAndSplitRouteSingleDevicePinningEncodeAccurately() = runBlocking {
        val captured = mutableListOf<Pair<String, JSONObject>>()
        val transport = WorkspaceTransport { op, args ->
            captured.add(op to args)
            when (op) {
                "teams.list" -> syntheticTeamsJson()
                "dispatch.clips" -> JSONObject()
                    .put("spaces_enabled", true)
                    .put("local_user_id", selfUserId)
                    .put("local_device_id", selfDeviceId)
                    .put("missing_ids", JSONArray())
                    .put(
                        "clips",
                        JSONArray()
                            .put(clipJson(clipCleanId))
                            .put(clipJson(clipPersonalId, spaceId = "work"))
                    )
                "dispatch.screen" -> syntheticScreenJson(includeSecret = false, includePersonal = true, targetSpace = "personal")
                "dispatch.send", "dispatch.split_route" -> syntheticBatchReceiptJson()
                "dispatch.receipts" -> JSONObject().put("batches", JSONArray())
                "dispatch.history" -> JSONObject().put("dispatches", JSONArray())
                else -> error("Unexpected op $op")
            }
        }

        val controller = TeamDispatchController(TeamDispatchRepository(transport))
        controller.loadInitial(listOf(clipCleanId), preferredTeamId = teamAId)
        controller.switchMode(DispatchMode.TEAM_SEND)
        controller.updateState {
            it.copy(
                sendScope = TeamSendScope.INDIVIDUAL,
                sendOnlineOnly = true,
                sendNote = "For review"
            )
        }
        controller.toggleMemberDevice(mayaUserId, mayaLaptopId)
        controller.toggleMemberDevice(arjunUserId, arjunDeskId)
        // With onlineOnly=true, only Maya Laptop is sent.
        val reviewed = mapOf(clipCleanId to "1".repeat(64))
        assertTrue(controller.submitTeamSend(reviewed).isSuccess)
        val sendReq = captured.last { it.first == "dispatch.send" }.second
        assertEquals(teamAId, sendReq.getString("team_circle_id"))
        assertEquals(true, sendReq.getBoolean("online_only"))
        assertEquals("For review", sendReq.getString("note"))
        val sentDevices = sendReq.getJSONArray("recipient_device_ids")
        assertEquals(1, sentDevices.length())
        assertEquals(mayaLaptopId, sentDevices.getString(0))

        // Now test Split & Route with overlapping clips + single-device pin + isolated private notes.
        controller.switchMode(DispatchMode.SPLIT_ROUTE)
        controller.toggleMemberDevice(mayaUserId, mayaPhoneId) // Maya now has both Laptop + Phone checked
        controller.updateState {
            it.copy(
                splitCheckedClipIds = setOf(clipCleanId),
                splitNotesByMember = mapOf(
                    mayaUserId to "Private note for Maya",
                    arjunUserId to "Private note for Arjun"
                )
            )
        }
        // Assign clipCleanId to Maya (all checked devices: Laptop + Phone)
        assertEquals(1, controller.assignCheckedToMember(mayaUserId))
        // Pin clipPersonalId exclusively to Maya Phone, and also overlap clipCleanId to Arjun
        controller.updateState { it.copy(splitCheckedClipIds = setOf(clipPersonalId)) }
        assertEquals(1, controller.assignCheckedToMember(mayaUserId, pinDeviceId = mayaPhoneId))
        controller.toggleRouteClipForMember(clipCleanId, arjunUserId)

        // A tap queued before adding the second clip cannot expand to the new set.
        assertTrue(controller.submitSplitRoute(reviewed).isFailure)
        assertTrue(captured.none { it.first == "dispatch.split_route" })
        assertTrue(controller.submitSplitRoute(reviewed + (clipPersonalId to "3".repeat(64))).isSuccess)
        val splitReq = captured.last { it.first == "dispatch.split_route" }.second
        assertEquals(teamAId, splitReq.getString("team_circle_id"))
        val versions = splitReq.getJSONObject("review_versions")
        assertEquals(2, versions.length())
        assertEquals("1".repeat(64), versions.getString(clipCleanId))
        assertEquals("3".repeat(64), versions.getString(clipPersonalId))
        val routes = splitReq.getJSONArray("routes")
        // Route 0: Maya (Laptop + Phone) -> clipCleanId
        // Route 1: Maya (Phone pinned) -> clipPersonalId
        // Route 2: Arjun (Workstation) -> clipCleanId
        assertEquals(3, routes.length())
        assertEquals(mayaUserId, routes.getJSONObject(0).getString("recipient_user_id"))
        assertEquals(2, routes.getJSONObject(0).getJSONArray("recipient_device_ids").length())
        assertEquals("Private note for Maya", routes.getJSONObject(0).getString("note"))
        assertEquals(1, routes.getJSONObject(1).getJSONArray("recipient_device_ids").length())
        assertEquals(mayaPhoneId, routes.getJSONObject(1).getJSONArray("recipient_device_ids").getString(0))
        assertEquals(arjunUserId, routes.getJSONObject(2).getString("recipient_user_id"))
        assertEquals("Private note for Arjun", routes.getJSONObject(2).getString("note"))

        // Single-Circle Lock: switching Team Circle clears unsent routes and sets notice!
        controller.updateState { it.copy(overriddenClipIds = setOf(clipCleanId)) }
        controller.switchTeam(teamBId)
        assertTrue(controller.state.splitRoutesByClip.isEmpty())
        assertTrue(controller.state.splitDeviceOnlyRoutes.isEmpty())
        assertTrue(controller.state.sendNote.isEmpty())
        assertTrue(controller.state.splitNotesByMember.isEmpty())
        assertTrue(controller.state.overriddenClipIds.isEmpty())
        assertTrue(controller.state.selectedSendClipIds.isEmpty())
        assertTrue(controller.state.batches.isEmpty())
        assertNotNull(controller.state.circleSwitchNotice)
    }

    private fun reviewController(
        clip: () -> JSONObject?,
        mutation: (String, JSONObject) -> JSONObject
    ): TeamDispatchController {
        val transport = WorkspaceTransport { op, args ->
            when (op) {
                "teams.list" -> syntheticTeamsJson()
                "dispatch.clips" -> JSONObject()
                    .put("local_user_id", selfUserId)
                    .put("local_device_id", selfDeviceId)
                    .put("clips", JSONArray().apply { clip()?.let { put(it) } })
                "dispatch.screen" -> syntheticScreenJson()
                "dispatch.receipts" -> JSONObject().put("batches", JSONArray())
                "dispatch.history" -> JSONObject().put("dispatches", JSONArray())
                else -> mutation(op, args)
            }
        }
        return TeamDispatchController(TeamDispatchRepository(transport))
    }

    @Test
    fun unversionedClipsStillPreviewButCannotBeSentOrRouted() = runBlocking {
        for (badVersion in listOf(null, JSONObject.NULL, "  ", 123)) {
            var submitted = false
            val controller = reviewController(
                clip = { clipJson(clipCleanId).put("review_version", badVersion) }
            ) { _, _ ->
                submitted = true
                syntheticBatchReceiptJson()
            }
            controller.loadInitial(listOf(clipCleanId), preferredTeamId = teamAId)
            controller.toggleMemberDevice(mayaUserId, mayaLaptopId)
            val preview = controller.state.clips.single()
            assertEquals("Synthetic release note", preview.previewText)
            assertNull(preview.reviewVersion)
            assertTrue(controller.submitTeamSend().isFailure)
            assertEquals(1, controller.assignCheckedToMember(mayaUserId))
            assertTrue(controller.submitSplitRoute().isFailure)
            assertFalse(submitted)
        }
    }

    @Test
    fun rejectedSendAndSplitReloadSameSpaceEditAndRequireFreshApproval() = runBlocking {
        for (operation in listOf("dispatch.send", "dispatch.split_route")) {
            var edited = false
            var submissions = 0
            val controller = reviewController(clip = {
                if (edited) clipJson(clipSecretId, preview = "Edited").put("review_version", "a".repeat(64))
                else clipJson(clipSecretId, preview = "Original")
            }) { op, args ->
                assertEquals(operation, op)
                assertEquals("2".repeat(64), args.getJSONObject("review_versions").getString(clipSecretId))
                submissions++
                edited = true
                error("Clip changed")
            }
            controller.loadInitial(listOf(clipSecretId), preferredTeamId = teamAId)
            controller.toggleMemberDevice(mayaUserId, mayaLaptopId)
            val original = mapOf(clipSecretId to requireNotNull(controller.state.clips.single().reviewVersion))
            assertFalse(controller.tapShieldOverride(clipSecretId))
            assertTrue(controller.tapShieldOverride(clipSecretId))
            assertEquals(1, controller.assignCheckedToMember(mayaUserId))
            val result = if (operation == "dispatch.send") controller.submitTeamSend(original)
                else controller.submitSplitRoute(original)
            assertTrue(result.isFailure)
            assertEquals(1, submissions)
            val refreshed = controller.state
            assertEquals("Edited", refreshed.clips.single().previewText)
            assertEquals("a".repeat(64), refreshed.clips.single().reviewVersion)
            assertTrue(refreshed.selectedSendClipIds.isEmpty())
            assertTrue(refreshed.splitRoutesByClip.isEmpty())
            assertTrue(refreshed.overriddenClipIds.isEmpty())
            assertNull(refreshed.confirmOverrideClipId)
            assertEquals("Clip changed", refreshed.dispatchError)

            // Even after fresh approval, a delayed callback from the old composition must fail.
            controller.toggleSendClip(clipSecretId)
            controller.toggleSplitCheckClip(clipSecretId)
            assertEquals(1, controller.assignCheckedToMember(mayaUserId))
            assertFalse(controller.tapShieldOverride(clipSecretId))
            assertTrue(controller.tapShieldOverride(clipSecretId))
            assertTrue(controller.submitTeamSend(original).isFailure)
            assertTrue(controller.submitSplitRoute(original).isFailure)
            assertEquals(1, submissions)
        }
    }

    @Test
    fun updatesDuringSendOrRetryHideStaleReviewsThenReloadDeletedClip() = runBlocking {
        for (operation in listOf("dispatch.send", "dispatch.retry")) {
            val started = CompletableDeferred<Unit>()
            val resume = CountDownLatch(1)
            var deleted = false
            var reads = 0
            val controller = reviewController(clip = {
                reads++
                if (deleted) null else clipJson(clipSecretId)
            }) { op, _ ->
                assertEquals(operation, op)
                started.complete(Unit)
                check(resume.await(5, TimeUnit.SECONDS))
                deleted = true
                if (op == "dispatch.retry") error("Retry rejected")
                syntheticBatchReceiptJson()
            }
            val ids = listOf(clipSecretId)
            controller.loadInitial(ids, preferredTeamId = teamAId)
            controller.toggleMemberDevice(mayaUserId, mayaLaptopId)
            assertFalse(controller.tapShieldOverride(clipSecretId))
            if (operation == "dispatch.send") assertTrue(controller.tapShieldOverride(clipSecretId))
            val action = async {
                if (operation == "dispatch.send") controller.submitTeamSend().isSuccess
                else controller.retryDispatch(dispatchMayaId).isSuccess
            }
            try {
                withTimeout(5_000) { started.await() }
                repeat(2) { controller.loadInitial(ids, preferredTeamId = teamAId) }
                assertEquals(1, reads)
                assertTrue(controller.state.loading)
                assertTrue(controller.state.clips.isEmpty())
                assertNull(controller.state.screenResult)
                assertNull(controller.state.confirmOverrideClipId)
                assertTrue(controller.state.overriddenClipIds.isEmpty())
            } finally {
                resume.countDown()
            }
            assertEquals(operation == "dispatch.send", action.await())
            assertEquals(3, reads) // Initial pool, one refreshed pool and one explicit missing-ID lookup.
            assertFalse(controller.state.loading)
            assertTrue(controller.state.selectedSendClipIds.isEmpty())
            assertTrue(controller.state.clips.isEmpty())
            assertEquals(ids, controller.state.missingInitialIds)
            assertTrue(controller.submitTeamSend().isFailure)
        }
    }

    @Test
    fun interruptedRefreshIsNotAnErrorAndTheNextResumeCanReload() = runBlocking {
        for (interrupted in listOf("teams.list", "dispatch.clips", "dispatch.screen", "dispatch.receipts", "dispatch.history")) {
            var interrupt = true
            val transport = WorkspaceTransport { op, _ ->
                if (interrupt && op == interrupted) throw CancellationException("Backgrounded")
                when (op) {
                    "teams.list" -> syntheticTeamsJson()
                    "dispatch.clips" -> JSONObject()
                        .put("local_user_id", selfUserId)
                        .put("local_device_id", selfDeviceId)
                        .put("clips", JSONArray().put(clipJson(clipCleanId)))
                    "dispatch.screen" -> syntheticScreenJson(includeSecret = false)
                    "dispatch.receipts" -> JSONObject().put("batches", JSONArray())
                    "dispatch.history" -> JSONObject().put("dispatches", JSONArray())
                    else -> error("Unexpected op $op")
                }
            }
            val controller = TeamDispatchController(TeamDispatchRepository(transport))
            val ids = listOf(clipCleanId)
            val failure = runCatching { controller.loadInitial(ids, preferredTeamId = teamAId) }.exceptionOrNull()
            assertTrue(interrupted, failure is CancellationException)
            with(controller.state) {
                assertNull(loadError)
                assertNull(screenError)
                assertNull(receiptsError)
                assertNull(historyError)
                assertFalse(loading || screening || receiptsLoading || historyLoading)
            }
            interrupt = false
            controller.loadInitial(ids, preferredTeamId = teamAId)
            assertEquals(ids.toSet(), controller.state.selectedSendClipIds)
            assertNotNull(controller.state.screenResult)
        }
    }

    @Test
    fun choosingTheFirstTeamKeepsTheDraftAndDoesNotWidenRecipients() = runBlocking {
        val controller = TeamDispatchController(TeamDispatchRepository(WorkspaceTransport { op, _ ->
            when (op) {
                "teams.list" -> syntheticTeamsJson()
                "dispatch.clips" -> JSONObject()
                    .put("local_user_id", selfUserId)
                    .put("local_device_id", selfDeviceId)
                    .put("clips", JSONArray().put(clipJson(clipCleanId)))
                "dispatch.screen" -> syntheticScreenJson(includeSecret = false)
                "dispatch.receipts" -> JSONObject().put("batches", JSONArray())
                "dispatch.history" -> JSONObject().put("dispatches", JSONArray())
                else -> error("Unexpected op $op")
            }
        }))
        controller.loadInitial(listOf(clipCleanId, clipMissingId))
        assertNull(controller.state.activeTeam)
        assertEquals(setOf(clipCleanId), controller.state.selectedSendClipIds)
        controller.updateState { it.copy(
            sendNote = "For review",
            sendOnlineOnly = true,
            sendSelectedMemberIds = setOf(mayaUserId, selfUserId),
            selectedDevicesByMember = mapOf(mayaUserId to setOf(mayaLaptopId), selfUserId to setOf(selfDeviceId))
        ) }

        controller.switchTeam(teamAId)
        val draft = controller.state
        assertEquals(teamAId, draft.activeTeam?.id)
        assertEquals(setOf(clipCleanId), draft.selectedSendClipIds)
        assertEquals(listOf(clipMissingId), draft.missingInitialIds)
        assertEquals("For review", draft.sendNote)
        assertTrue(draft.sendOnlineOnly)
        assertEquals(TeamSendScope.INDIVIDUAL, draft.sendScope)
        assertEquals(setOf(mayaUserId), draft.sendSelectedMemberIds)
        assertEquals(mapOf(mayaUserId to setOf(mayaLaptopId)), draft.selectedDevicesByMember)
    }

    @Test
    fun refreshAfterTeamSetupSelectsTheNewSingleTeamAndKeepsTheDraft() = runBlocking {
        var joined = false
        val controller = TeamDispatchController(TeamDispatchRepository(WorkspaceTransport { op, _ ->
            when (op) {
                "teams.list" -> if (joined) {
                    syntheticTeamsJson().also { it.getJSONArray("teams").remove(1) }
                } else {
                    JSONObject().put("teams", JSONArray())
                }
                "dispatch.clips" -> JSONObject()
                    .put("local_user_id", selfUserId)
                    .put("local_device_id", selfDeviceId)
                    .put("clips", JSONArray().put(clipJson(clipCleanId)))
                "dispatch.screen" -> syntheticScreenJson(includeSecret = false)
                "dispatch.receipts" -> JSONObject().put("batches", JSONArray())
                "dispatch.history" -> JSONObject().put("dispatches", JSONArray())
                else -> error("Unexpected op $op")
            }
        }))
        val clips = listOf(clipCleanId)
        controller.loadInitial(clips)
        controller.updateState { it.copy(sendNote = "Please review") }

        joined = true
        controller.loadInitial(clips)
        val draft = controller.state
        assertEquals(teamAId, draft.activeTeam?.id)
        assertEquals(clips.toSet(), draft.selectedSendClipIds)
        assertEquals("Please review", draft.sendNote)
        assertEquals(TeamSendScope.INDIVIDUAL, draft.sendScope)
        assertTrue(draft.selectedDevicesByMember.isEmpty())
        assertTrue(draft.sendSelectedMemberIds.isEmpty())
        assertFalse(draft.validateTeamSend().isValid)
    }

    @Test
    fun missingTeamAfterRefreshDoesNotReuseDraftOrSelectAnotherTeam() = runBlocking {
        var removed = false
        val transport = WorkspaceTransport { op, _ ->
            when (op) {
                "teams.list" -> syntheticTeamsJson().also { if (removed) it.getJSONArray("teams").remove(0) }
                "dispatch.clips" -> JSONObject()
                    .put("local_user_id", selfUserId)
                    .put("local_device_id", selfDeviceId)
                    .put("clips", JSONArray().put(clipJson(clipCleanId)))
                "dispatch.screen" -> syntheticScreenJson(includeSecret = false)
                "dispatch.receipts" -> JSONObject().put("batches", JSONArray())
                "dispatch.history" -> JSONObject().put("dispatches", JSONArray())
                else -> error("Unexpected op $op")
            }
        }
        val controller = TeamDispatchController(TeamDispatchRepository(transport))
        controller.loadInitial(listOf(clipCleanId), preferredTeamId = teamAId)
        controller.updateState { it.copy(
            sendNote = "Team A only",
            splitNotesByMember = mapOf(mayaUserId to "Synthetic note"),
            splitRoutesByClip = mapOf(clipCleanId to setOf(mayaUserId)),
            splitDeviceOnlyRoutes = mapOf(clipCleanId to mapOf(mayaUserId to mayaPhoneId)),
            overriddenClipIds = setOf(clipCleanId)
        ) }
        removed = true
        repeat(2) { controller.loadInitial(listOf(clipCleanId), preferredTeamId = teamAId) }
        val state = controller.state
        assertNull(state.activeTeam)
        assertNull(state.selectedTeamId)
        assertTrue(state.sendNote.isEmpty())
        assertTrue(state.selectedSendClipIds.isEmpty())
        assertTrue(state.splitRoutesByClip.isEmpty())
        assertTrue(state.splitDeviceOnlyRoutes.isEmpty())
        assertTrue(state.splitNotesByMember.isEmpty())
        assertTrue(state.overriddenClipIds.isEmpty())
        assertTrue(controller.submitTeamSend().isFailure)
        controller.switchTeam(teamBId)
        assertEquals(teamBId, controller.state.activeTeam?.id)
    }

    @Test
    fun stalePinEmptyDeviceSetAndMissingAttachmentRejectEntirePlan() = runBlocking {
        val submissions = mutableListOf<String>()
        val transport = WorkspaceTransport { op, _ ->
            when (op) {
                "teams.list" -> syntheticTeamsJson()
                "dispatch.clips" -> JSONObject()
                    .put("local_user_id", selfUserId)
                    .put("local_device_id", selfDeviceId)
                    .put("clips", JSONArray()
                        .put(clipJson(clipCleanId))
                        .put(clipJson(clipPersonalId))
                        .put(clipJson(clipOfflineId, availability = "remote_online")))
                "dispatch.screen" -> syntheticScreenJson(includeSecret = false, includePersonal = true, targetSpace = "personal")
                "dispatch.receipts" -> JSONObject().put("batches", JSONArray())
                "dispatch.history" -> JSONObject().put("dispatches", JSONArray())
                "dispatch.send", "dispatch.split_route" -> syntheticBatchReceiptJson().also { submissions.add(op) }
                else -> error("Unexpected op $op")
            }
        }
        val controller = TeamDispatchController(TeamDispatchRepository(transport))
        controller.loadInitial(listOf(clipCleanId, clipPersonalId), preferredTeamId = teamAId)
        controller.toggleMemberDevice(mayaUserId, mayaLaptopId)
        val routes = mapOf(clipCleanId to setOf(mayaUserId), clipPersonalId to setOf(mayaUserId))
        controller.updateState { it.copy(
            splitRoutesByClip = routes,
            splitDeviceOnlyRoutes = mapOf(clipCleanId to mapOf(mayaUserId to arjunDeskId))
        ) }
        assertTrue(controller.submitSplitRoute().isFailure)
        controller.updateState { it.copy(
            splitDeviceOnlyRoutes = mapOf(clipCleanId to mapOf(mayaUserId to mayaPhoneId)),
            selectedDevicesByMember = mapOf(mayaUserId to emptySet())
        ) }
        assertTrue(controller.submitSplitRoute().isFailure)
        controller.updateState { it.copy(
            sendScope = TeamSendScope.INDIVIDUAL,
            sendSelectedMemberIds = setOf(mayaUserId)
        ) }
        assertTrue(controller.submitTeamSend().isFailure)
        for (unavailable in listOf(clipMissingId, clipOfflineId)) {
            controller.updateState { it.copy(
                sendScope = TeamSendScope.ENTIRE_TEAM,
                selectedSendClipIds = setOf(clipCleanId, unavailable),
                selectedDevicesByMember = mapOf(mayaUserId to setOf(mayaLaptopId)),
                splitRoutesByClip = routes + (unavailable to setOf(mayaUserId))
            ) }
            assertTrue(controller.submitTeamSend().isFailure)
            assertTrue(controller.submitSplitRoute().isFailure)
        }
        assertTrue(submissions.isEmpty())
    }

    @Test
    fun cancelNeverMutatesOptimisticallyOnErrorAndRefreshesOnRealSuccess() = runBlocking {
        var shouldFailCancel = true
        var currentMayaState = "AwaitingConsent"
        val opsCalled = mutableListOf<String>()

        val transport = WorkspaceTransport { op, args ->
            opsCalled.add(op)
            when (op) {
                "teams.list" -> syntheticTeamsJson()
                "dispatch.clips" -> JSONObject()
                    .put("spaces_enabled", false)
                    .put("local_user_id", selfUserId)
                    .put("local_device_id", selfDeviceId)
                    .put("missing_ids", JSONArray())
                    .put("clips", JSONArray().put(clipJson(clipCleanId)))
                "dispatch.screen" -> syntheticScreenJson(includeSecret = false)
                "dispatch.receipts" -> JSONObject().put(
                    "batches",
                    JSONArray().put(syntheticBatchReceiptJson(mayaState = currentMayaState))
                )
                "dispatch.history" -> JSONObject().put(
                    "dispatches",
                    JSONArray().put(
                        JSONObject()
                            .put("dispatch_id", dispatchMayaId)
                            .put("batch_id", batchId1)
                            .put("team_circle_id", teamAId)
                            .put("team_circle_name", "Design Lab")
                            .put("direction", "outgoing")
                            .put("sender_user_id", selfUserId)
                            .put("sender_user_name", "Local User")
                            .put("sender_device_id", selfDeviceId)
                            .put("sender_device_name", "Test Phone")
                            .put("recipient_user_id", mayaUserId)
                            .put("recipient_user_name", "Maya Lin")
                            .put("recipient_initials", "ML")
                            .put("recipient_device_id", mayaLaptopId)
                            .put("recipient_device_name", "Maya Laptop")
                            .put("state", currentMayaState)
                            .put("cancellable", DispatchWireState.fromWire(currentMayaState).isCancellable)
                            .put("retryable", DispatchWireState.fromWire(currentMayaState).isRetryable)
                            .put("note", "Sprint assets")
                            .put("item_count", 1)
                            .put("accepted_item_count", 0)
                            .put("total_bytes", 512L)
                            .put("transferred_bytes", 0L)
                            .put("blake3_receipt", JSONObject.NULL)
                            .put("error", JSONObject.NULL)
                            .put("expires_at_ms", 1_700_014_400_000L)
                            .put("created_at_ms", 1_700_000_050_000L)
                            .put("updated_at_ms", 1_700_000_060_000L)
                            .put(
                                "items",
                                JSONArray().put(
                                    JSONObject()
                                        .put("item_index", 0)
                                        .put("team_item_id", clipCleanId)
                                        .put("source_paste_id", clipCleanId)
                                        .put("primary_type", "Text")
                                        .put("title_preview", "Synthetic release note")
                                        .put("total_size_bytes", 512L)
                                        .put("sender_overridden_secret", false)
                                        .put("decision", "pending")
                                )
                            )
                    )
                )
                "dispatch.cancel" -> {
                    assertEquals(dispatchMayaId, args.getString("dispatch_id"))
                    if (shouldFailCancel) {
                        throw IllegalStateException("dispatch already completed on peer")
                    }
                    currentMayaState = "Cancelled"
                    JSONObject()
                        .put("dispatch_id", dispatchMayaId)
                        .put("cancelled", true)
                        .put("state", "Cancelled")
                        .put("error", JSONObject.NULL)
                        .put("updated_at_ms", 1_700_000_090_000L)
                }
                "dispatch.retry" -> {
                    assertEquals(dispatchMayaId, args.getString("dispatch_id"))
                    syntheticBatchReceiptJson(batchId = batchIdRetry, mayaState = "Offering")
                        .put("retried_from_dispatch_id", dispatchMayaId)
                }
                else -> error("Unexpected op $op")
            }
        }

        val controller = TeamDispatchController(TeamDispatchRepository(transport))
        controller.loadInitial(emptyList(), preferredTeamId = teamAId)
        assertEquals(1, controller.state.batches.size)
        assertEquals(1, controller.state.history.size)
        assertEquals(1, controller.state.history.first().items.size)

        // 1) Failed cancel MUST NOT flip row state optimistically!
        val failed = controller.cancelDispatch(dispatchMayaId)
        assertTrue(failed.isFailure)
        assertEquals(
            DispatchWireState.AWAITING_CONSENT,
            controller.state.batches.first().deviceReceipts.first().state
        )
        assertTrue(controller.state.cancellingDispatchIds.isEmpty())

        // 2) Real cancel updates state from engine response AND refreshes receipts + history.
        shouldFailCancel = false
        opsCalled.clear()
        val cancelled = controller.cancelDispatch(dispatchMayaId)
        assertTrue(cancelled.isSuccess)
        assertEquals(DispatchWireState.CANCELLED, controller.state.batches.first().deviceReceipts.first().state)
        assertEquals(DispatchWireState.CANCELLED, controller.state.history.first().state)
        assertTrue(opsCalled.contains("dispatch.cancel"))
        assertTrue(opsCalled.contains("dispatch.receipts"))
        assertTrue(opsCalled.contains("dispatch.history"))

        // 3) Retry cancelled dispatch returns real new batch receipt and switches focus.
        val retried = controller.retryDispatch(dispatchMayaId, 14_400L)
        assertTrue(retried.isSuccess)
        assertEquals(dispatchMayaId, retried.getOrThrow().retriedFromDispatchId)
        assertEquals(batchIdRetry, retried.getOrThrow().batch.batchId)
        assertEquals(DispatchSection.RECEIPTS, controller.state.section)
    }

    @Test
    fun aSendWhoseAnswerWasLostIsNeverSentTwice() = runBlocking {
        for (receiptsFail in listOf(false, true)) {
            var submissions = 0
            var receiptsDown = false
            val controller = TeamDispatchController(TeamDispatchRepository(WorkspaceTransport { op, _ ->
                when (op) {
                    "teams.list" -> syntheticTeamsJson()
                    "dispatch.clips" -> JSONObject()
                        .put("local_user_id", selfUserId)
                        .put("local_device_id", selfDeviceId)
                        .put("clips", JSONArray().put(clipJson(clipCleanId)))
                    "dispatch.screen" -> syntheticScreenJson(includeSecret = false)
                    "dispatch.receipts" -> {
                        check(!receiptsDown) { "Vault is busy" }
                        JSONObject().put("batches", JSONArray().apply {
                            if (submissions > 0) {
                                put(syntheticBatchReceiptJson().put("created_at_ms", System.currentTimeMillis()))
                            }
                        })
                    }
                    "dispatch.send" -> {
                        submissions++
                        receiptsDown = receiptsFail
                        error("The answer was lost")
                    }
                    else -> JSONObject().put("dispatches", JSONArray())
                }
            }))
            controller.loadInitial(listOf(clipCleanId), preferredTeamId = teamAId)
            controller.toggleMemberDevice(mayaUserId, mayaLaptopId)
            val first = controller.submitTeamSend()
            assertTrue(first.isFailure)
            if (!receiptsFail) assertEquals(SEND_POSSIBLY_FOUND, controller.state.dispatchError)
            if (receiptsFail) {
                assertEquals(SEND_UNCONFIRMED, controller.state.dispatchError)
                assertEquals(EARLIER_SEND_UNKNOWN, controller.submitTeamSend().exceptionOrNull()?.message)
                receiptsDown = false
                assertEquals(SEND_POSSIBLY_FOUND, controller.submitTeamSend().exceptionOrNull()?.message)
            }
            assertEquals(1, submissions)
            assertEquals(DispatchSection.RECEIPTS, controller.state.section)
            assertEquals(batchId1, controller.state.focusedBatchId)
        }
    }

    @Test
    fun dispatchSendFailureNeverFakesSuccessOrReceipts() = runBlocking {
        val transport = WorkspaceTransport { op, _ ->
            when (op) {
                "teams.list" -> syntheticTeamsJson()
                "dispatch.clips" -> JSONObject()
                    .put("spaces_enabled", false)
                    .put("local_user_id", selfUserId)
                    .put("local_device_id", selfDeviceId)
                    .put("missing_ids", JSONArray())
                    .put("clips", JSONArray().put(clipJson(clipCleanId)))
                "dispatch.screen" -> syntheticScreenJson(includeSecret = false)
                "dispatch.receipts" -> JSONObject().put("batches", JSONArray())
                "dispatch.history" -> JSONObject().put("dispatches", JSONArray())
                "dispatch.send" -> throw RuntimeException("peer handshake rejected")
                else -> error("Unexpected op $op")
            }
        }

        val controller = TeamDispatchController(TeamDispatchRepository(transport))
        controller.loadInitial(listOf(clipCleanId), preferredTeamId = teamAId)
        controller.toggleMemberDevice(mayaUserId, mayaLaptopId)
        val res = controller.submitTeamSend()

        assertTrue(res.isFailure)
        assertEquals("peer handshake rejected", controller.state.dispatchError)
        assertEquals(DispatchSection.COMPOSE, controller.state.section)
        assertTrue(controller.state.batches.isEmpty())
    }

    @Test
    fun parsesAllEightWireStatesAndHistoryRequestArgs() {
        val pairs = listOf(
            "QueuedOffline" to Triple(DispatchWireState.QUEUED_OFFLINE, true, false),
            "Offering" to Triple(DispatchWireState.OFFERING, true, false),
            "AwaitingConsent" to Triple(DispatchWireState.AWAITING_CONSENT, true, false),
            "Streaming" to Triple(DispatchWireState.STREAMING, true, false),
            "AcceptedVerified" to Triple(DispatchWireState.ACCEPTED_VERIFIED, false, false),
            "Declined" to Triple(DispatchWireState.DECLINED, false, true),
            "Failed" to Triple(DispatchWireState.FAILED, false, true),
            "Cancelled" to Triple(DispatchWireState.CANCELLED, false, true)
        )
        pairs.forEach { (wire, expected) ->
            val parsed = DispatchWireState.fromWire(wire)
            assertEquals(expected.first, parsed)
            assertEquals(expected.second, parsed.isCancellable)
            assertEquals(expected.third, parsed.isRetryable)
            assertEquals(!expected.second, parsed.isTerminal)
        }

        val histReq = TeamDispatchWireCodec.buildHistoryRequest(
            teamCircleId = teamAId,
            direction = DispatchHistoryDirection.ALL,
            limit = 300,
            includeItems = true
        )
        assertEquals(teamAId, histReq.getString("team_circle_id"))
        assertEquals("all", histReq.getString("direction"))
        assertEquals(200, histReq.getInt("limit"))
        assertTrue(histReq.getBoolean("include_items"))

        val verified = TeamDispatchWireCodec.parseBatchReceipt(
            syntheticBatchReceiptJson(
                mayaState = "AcceptedVerified",
                mayaBlake3 = "abcdef0123456789abcdef0123456789",
                excludedIds = listOf(clipSecretId)
            )
        )
        assertEquals("abcdef0123456789abcdef0123456789", verified.deviceReceipts[0].blake3Receipt)
        assertEquals(1, verified.deviceReceipts[0].acceptedItemCount)
        assertEquals(listOf(clipSecretId), verified.excludedItemIds)
        assertEquals(ClipOcrStatus.PENDING, ClipOcrStatus.fromWire("pending"))
    }
}
