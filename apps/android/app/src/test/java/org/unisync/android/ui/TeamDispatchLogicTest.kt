package org.unisync.android.ui

import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.runBlocking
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
import org.unisync.android.ui.screens.ClipAvailability
import org.unisync.android.ui.screens.ClipOcrStatus
import org.unisync.android.ui.screens.DispatchHistoryDirection
import org.unisync.android.ui.screens.DispatchMode
import org.unisync.android.ui.screens.DispatchSection
import org.unisync.android.ui.screens.DispatchShieldPolicy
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
    fun parsesTeamsListExcludesLocalUserAndSelectsDefaultOnlineDevices() {
        val teams = TeamDispatchWireCodec.parseTeamsList(syntheticTeamsJson())
        assertEquals(2, teams.size)
        assertEquals(teamAId, teams[0].id)
        assertEquals("DL", teams[0].monogram)

        val recipients = TeamDispatchLogic.nonSelfMembers(teams[0], selfUserId)
        assertEquals(listOf(mayaUserId, arjunUserId), recipients.map { it.id })

        val defaults = TeamDispatchLogic.defaultDevicesByMember(recipients)
        // Maya has 1 online + 1 offline -> online selected by default.
        assertEquals(setOf(mayaLaptopId), defaults[mayaUserId])
        // Arjun has only offline devices -> fallback to first device.
        assertEquals(setOf(arjunDeskId), defaults[arjunUserId])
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
        controller.loadInitial(listOf(clipPersonalId, clipCleanId, clipMissingId))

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
        controller.loadInitial(listOf(clipCleanId, clipSecretId))
        controller.switchMode(DispatchMode.TEAM_SEND)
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
        assertEquals(900L, controller.state.ttlSecs)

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
        controller.loadInitial(listOf(clipCleanId))
        controller.switchMode(DispatchMode.TEAM_SEND)
        controller.updateState {
            it.copy(
                sendScope = TeamSendScope.INDIVIDUAL,
                sendOnlineOnly = true,
                sendNote = "For review"
            )
        }
        // Default selectedDevicesByMember has Maya Laptop (online) and Arjun Workstation (offline).
        // With onlineOnly=true, only Maya Laptop is sent!
        assertTrue(controller.submitTeamSend().isSuccess)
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

        assertTrue(controller.submitSplitRoute().isSuccess)
        val splitReq = captured.last { it.first == "dispatch.split_route" }.second
        assertEquals(teamAId, splitReq.getString("team_circle_id"))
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
        controller.switchTeam(teamBId)
        assertTrue(controller.state.splitRoutesByClip.isEmpty())
        assertTrue(controller.state.splitDeviceOnlyRoutes.isEmpty())
        assertNotNull(controller.state.circleSwitchNotice)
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
        controller.loadInitial(emptyList())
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
        controller.loadInitial(listOf(clipCleanId))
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

    @Test
    fun stateVersionReloadPrunesInvisibleClipsRoutesOverridesAndVerdicts() = runBlocking {
        var workSafeActive = false
        val opsAfterBump = mutableListOf<Pair<String, JSONObject>>()
        var recordOps = false

        val transport = WorkspaceTransport { op, args ->
            if (recordOps) opsAfterBump.add(op to args)
            when (op) {
                "teams.list" -> syntheticTeamsJson()
                "dispatch.clips" -> {
                    if (workSafeActive) {
                        if (args.has("ids")) {
                            JSONObject()
                                .put("spaces_enabled", true)
                                .put("local_user_id", selfUserId)
                                .put("local_device_id", selfDeviceId)
                                .put("missing_ids", JSONArray(listOf(clipPersonalId, clipSecretId)))
                                .put("clips", JSONArray())
                        } else {
                            JSONObject()
                                .put("spaces_enabled", true)
                                .put("local_user_id", selfUserId)
                                .put("local_device_id", selfDeviceId)
                                .put("missing_ids", JSONArray())
                                .put("clips", JSONArray().put(clipJson(clipCleanId)))
                        }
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
                                    .put(clipJson(clipSecretId, preview = "synthetic_secret_token"))
                                    .put(clipJson(clipPersonalId, spaceId = "personal"))
                            )
                    }
                }
                "dispatch.screen" -> {
                    if (workSafeActive) {
                        syntheticScreenJson(includeSecret = false, includePersonal = false)
                    } else {
                        syntheticScreenJson(includeSecret = true, includePersonal = true)
                    }
                }
                "dispatch.receipts" -> JSONObject().put("batches", JSONArray())
                "dispatch.history" -> JSONObject().put("dispatches", JSONArray())
                else -> error("Unexpected op $op")
            }
        }

        val controller = TeamDispatchController(TeamDispatchRepository(transport))
        val initial = listOf(clipCleanId, clipPersonalId, clipSecretId)
        controller.loadInitial(initial)

        // Stage selections, 2-step override, split routes, and single-device pin before stateVersion bump.
        assertFalse(controller.tapShieldOverride(clipSecretId))
        assertTrue(controller.tapShieldOverride(clipSecretId))
        assertEquals(setOf(clipSecretId), controller.state.overriddenClipIds)

        controller.updateState { it.copy(splitCheckedClipIds = setOf(clipCleanId, clipPersonalId, clipSecretId)) }
        assertEquals(3, controller.assignCheckedToMember(mayaUserId, pinDeviceId = mayaPhoneId))
        controller.updateState {
            it.copy(
                splitCheckedClipIds = setOf(clipPersonalId),
                openOverlapClipId = clipPersonalId,
                confirmOverrideClipId = clipPersonalId
            )
        }
        assertEquals(3, controller.state.verdicts.size)

        // Simulate stateVersion bump after Work Safe / Spaces change / backup.restore.
        workSafeActive = true
        recordOps = true
        controller.loadInitial(initial)

        val st = controller.state
        assertEquals(listOf(clipCleanId), st.clips.map { it.id })
        assertEquals(setOf(clipCleanId), st.selectedSendClipIds)
        assertTrue(st.splitCheckedClipIds.isEmpty())
        assertEquals(setOf(clipCleanId), st.splitRoutesByClip.keys)
        assertEquals(setOf(clipCleanId), st.splitDeviceOnlyRoutes.keys)
        assertTrue(st.overriddenClipIds.isEmpty())
        assertNull(st.confirmOverrideClipId)
        assertNull(st.openOverlapClipId)
        assertEquals(setOf(clipCleanId), st.verdicts.keys)
        assertEquals(listOf(clipPersonalId, clipSecretId), st.missingInitialIds)
        assertNotNull(st.visibilityPruneNotice)

        val opNames = opsAfterBump.map { it.first }
        assertTrue(opNames.contains("teams.list"))
        assertTrue(opNames.contains("dispatch.clips"))
        assertTrue(opNames.contains("dispatch.screen"))
        assertTrue(opNames.contains("dispatch.receipts"))
        assertTrue(opNames.contains("dispatch.history"))
        val rescreenIds = opsAfterBump.first { it.first == "dispatch.screen" }.second.getJSONArray("item_ids")
        assertEquals(1, rescreenIds.length())
        assertEquals(clipCleanId, rescreenIds.getString(0))
    }

    @Test
    fun requireVisibleErrorsSurfaceHonestlyAndRefreshClipPool() = runBlocking {
        var personalVisible = true
        var failScreenWithVisibility = false
        var failSendError: String? = null
        var failSplitError: String? = null
        var failRetryError: String? = null

        val transport = WorkspaceTransport { op, _ ->
            when (op) {
                "teams.list" -> syntheticTeamsJson()
                "dispatch.clips" -> {
                    val arr = JSONArray().put(clipJson(clipCleanId))
                    if (personalVisible) arr.put(clipJson(clipPersonalId, spaceId = "personal"))
                    JSONObject()
                        .put("spaces_enabled", true)
                        .put("local_user_id", selfUserId)
                        .put("local_device_id", selfDeviceId)
                        .put("missing_ids", JSONArray())
                        .put("clips", arr)
                }
                "dispatch.screen" -> {
                    if (failScreenWithVisibility) {
                        throw IllegalStateException("clip $clipPersonalId is not visible under Work Safe")
                    }
                    syntheticScreenJson(includeSecret = false, includePersonal = personalVisible, targetSpace = "personal")
                }
                "dispatch.send" -> {
                    failSendError?.let { throw IllegalStateException(it) }
                    syntheticBatchReceiptJson()
                }
                "dispatch.split_route" -> {
                    failSplitError?.let { throw IllegalStateException(it) }
                    syntheticBatchReceiptJson()
                }
                "dispatch.retry" -> {
                    failRetryError?.let { throw IllegalStateException(it) }
                    syntheticBatchReceiptJson(batchId = batchIdRetry).put("retried_from_dispatch_id", dispatchMayaId)
                }
                "dispatch.receipts" -> JSONObject().put("batches", JSONArray().put(syntheticBatchReceiptJson(mayaState = "Failed")))
                "dispatch.history" -> JSONObject().put("dispatches", JSONArray())
                else -> error("Unexpected op $op")
            }
        }

        val controller = TeamDispatchController(TeamDispatchRepository(transport))
        controller.loadInitial(listOf(clipCleanId, clipPersonalId))
        controller.switchMode(DispatchMode.TEAM_SEND)

        // 1) dispatch.screen require_visible failure clears stale verdicts and surfaces exact error.
        failScreenWithVisibility = true
        controller.runScreen(listOf(clipCleanId, clipPersonalId))
        assertNull(controller.state.screenResult)
        assertEquals("clip $clipPersonalId is not visible under Work Safe", controller.state.screenError)
        failScreenWithVisibility = false
        controller.runScreen(listOf(clipCleanId, clipPersonalId))
        assertEquals(2, controller.state.verdicts.size)

        // 2) dispatch.send require_visible rejection surfaces real error, never fakes receipt, and prunes invisible clip.
        personalVisible = false
        failSendError = "clip $clipPersonalId is hidden by Work Safe"
        val sendRes = controller.submitTeamSend()
        assertTrue(sendRes.isFailure)
        assertEquals("clip $clipPersonalId is hidden by Work Safe", controller.state.dispatchError)
        assertEquals(DispatchSection.COMPOSE, controller.state.section)
        assertEquals(listOf(clipCleanId), controller.state.clips.map { it.id })
        assertEquals(setOf(clipCleanId), controller.state.selectedSendClipIds)
        assertEquals(setOf(clipCleanId), controller.state.verdicts.keys)

        // 3) dispatch.split_route require_visible rejection surfaces real error and prunes invisible route.
        personalVisible = true
        controller.loadInitial(listOf(clipCleanId, clipPersonalId))
        controller.switchMode(DispatchMode.SPLIT_ROUTE)
        controller.toggleRouteClipForMember(clipPersonalId, mayaUserId)
        assertTrue(clipPersonalId in controller.state.splitRoutesByClip)
        personalVisible = false
        failSplitError = "clip $clipPersonalId was deleted (tombstone)"
        val splitRes = controller.submitSplitRoute()
        assertTrue(splitRes.isFailure)
        assertEquals("clip $clipPersonalId was deleted (tombstone)", controller.state.dispatchError)
        assertFalse(clipPersonalId in controller.state.splitRoutesByClip)
        assertEquals(DispatchSection.COMPOSE, controller.state.section)

        // 4) dispatch.retry require_visible rejection surfaces real error on receipts/history and never fakes a batch.
        failRetryError = "source clip expired and is no longer visible"
        val retryRes = controller.retryDispatch(dispatchMayaId)
        assertTrue(retryRes.isFailure)
        assertEquals("source clip expired and is no longer visible", controller.state.receiptsError)
        assertEquals("source clip expired and is no longer visible", controller.state.historyError)
        assertTrue(controller.state.batches.none { it.batchId == batchIdRetry })
    }

    @Test
    fun cancellationDuringReloadRethrowsWithoutSettingFakeErrors() = runBlocking {
        var cancelOp: String? = null
        val transport = WorkspaceTransport { op, _ ->
            if (op == cancelOp) throw CancellationException("StandaloneCoroutine was cancelled")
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
                else -> error("Unexpected op $op")
            }
        }

        val controller = TeamDispatchController(TeamDispatchRepository(transport))
        assertFalse(controller.hasLoaded)
        controller.loadInitial(listOf(clipCleanId))
        assertTrue(controller.hasLoaded)

        // 1) Cancellation mid-reload during teams.list rethrows without writing loadError.
        cancelOp = "teams.list"
        var loadCancelled = false
        try {
            controller.loadInitial(listOf(clipCleanId))
        } catch (_: CancellationException) {
            loadCancelled = true
        }
        assertTrue(loadCancelled)
        assertFalse(controller.state.loading)
        assertNull(controller.state.loadError)
        assertNull(controller.state.receiptsError)
        assertNull(controller.state.historyError)

        // 2) Cancellation mid-reload during dispatch.receipts rethrows without writing receiptsError or loadError.
        cancelOp = "dispatch.receipts"
        var receiptsCancelled = false
        try {
            controller.loadInitial(listOf(clipCleanId))
        } catch (_: CancellationException) {
            receiptsCancelled = true
        }
        assertTrue(receiptsCancelled)
        assertFalse(controller.state.loading)
        assertFalse(controller.state.receiptsLoading)
        assertNull(controller.state.loadError)
        assertNull(controller.state.receiptsError)

        // 3) Cancellation during dispatch.screen rethrows without clearing existing verdicts or writing screenError.
        cancelOp = "dispatch.screen"
        var screenCancelled = false
        try {
            controller.runScreen(listOf(clipCleanId))
        } catch (_: CancellationException) {
            screenCancelled = true
        }
        assertTrue(screenCancelled)
        assertFalse(controller.state.screening)
        assertNull(controller.state.screenError)
        assertNotNull(controller.state.screenResult)
    }
}
