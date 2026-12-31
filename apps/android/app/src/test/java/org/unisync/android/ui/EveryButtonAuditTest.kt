package org.unisync.android.ui

import android.content.Intent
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
import org.robolectric.annotation.Config
import org.unisync.android.nativebridge.OtpChannel
import org.unisync.android.nativebridge.OtpInfo
import org.unisync.android.nativebridge.PasteItem
import org.unisync.android.nativebridge.SmartLens
import org.unisync.android.service.UniSyncForegroundService
import org.unisync.android.ui.components.DockTab
import org.unisync.android.ui.screens.Delivery
import org.unisync.android.ui.screens.QuickShelfController
import org.unisync.android.ui.screens.ShelfCopyMode
import org.unisync.android.ui.screens.ShelfSpaceId
import org.unisync.android.ui.screens.ShelfSpaceScope
import org.unisync.android.ui.screens.ShelfTypeFilter
import org.unisync.android.ui.screens.ShelfWorkspaceTransport
import org.unisync.android.ui.screens.TAB_ALL
import org.unisync.android.ui.screens.TAB_PINNED
import org.unisync.android.ui.screens.TAB_TEAM
import org.unisync.android.ui.screens.TeamInboxWire
import org.unisync.android.ui.screens.TeamPolicyCatalog
import org.unisync.android.ui.screens.parseTransferActionOutcome
import org.unisync.android.ui.state.ClipFilter
import org.unisync.android.ui.state.PendingDeletes
import org.unisync.android.ui.state.promotePasteItemInList

/**
 * Every-button UI audit & regression test suite covering:
 * - Teams duration (`session`/`today`/`persistent`), join policy (`code_and_nearby`/`code_or_qr_only`/`locked`),
 *   and auto-accept delivery policy (`ask_every_time`/`auto_accept_under_10mb`/`auto_accept_all`) round-trips
 * - Team Inbox Accept All, Accept Subset, Save to Personal (normal & sensitive), Decline, and Dismiss actions
 * - Notification & shortcut deep-link routing (`EXTRA_OPEN_TAB`) to Teams, Team Inbox, Dispatch, Transfers, Circle, Codes, Capture
 * - Clipboard Smart Lenses, Pin/Unpin, Edit, Tag, Delete + Undo (`PendingDeletes` & Quick Shelf restore), and Keep Offline
 * - OTP Copy-Only vs Copy-&-Burn, Burn, and Dismiss actions (regression for Copy-Only honoring burnOtp = false)
 * - Direct File Transfer Accept/Decline/Cancel outcome parsing and Migration picker error reporting
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class EveryButtonAuditTest {

    companion object {
        private const val TEAM_ID = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
        private const val DISPATCH_ID = "10000000-0000-4000-8000-000000000001"
        private const val ITEM_TEXT_ID = "20000000-0000-4000-8000-000000000001"
        private const val ITEM_SECRET_ID = "20000000-0000-4000-8000-000000000002"
        private const val ITEM_OTP_ID = "20000000-0000-4000-8000-000000000003"
        private const val DEV_SELF = "11111111111111111111111111111111"
        private const val DEV_PEER = "22222222222222222222222222222222"
    }

    // -------------------------------------------------------------------------
    // 1. Teams Duration, Join Policy & Auto-Accept Policy Round-Trips
    // -------------------------------------------------------------------------

    @Test
    fun teamsPolicyCatalogCoversEveryDurationJoinAndAutoAcceptMode() {
        assertEquals(listOf("session", "today", "persistent"), TeamPolicyCatalog.durations.keys.toList())
        assertEquals(listOf("code_and_nearby", "code_or_qr_only", "locked"), TeamPolicyCatalog.joinPolicies.keys.toList())
        assertEquals(
            listOf("ask_every_time", "auto_accept_under_10mb", "auto_accept_all"),
            TeamPolicyCatalog.deliveryRules.keys.toList()
        )

        // Every (duration x joinPolicy) combination builds valid wire args matching Rust TeamTtlMode / TeamJoinPolicy.
        for (ttl in TeamPolicyCatalog.durations.keys) {
            for (joinPolicy in TeamPolicyCatalog.joinPolicies.keys) {
                val args = TeamPolicyCatalog.createTeamArgs(
                    name = "  Design Ops  ",
                    monogram = "d9!",
                    ttl = ttl,
                    joinPolicy = joinPolicy,
                    mesh = true,
                    stealth = true
                )
                assertEquals("Design Ops", args.getString("name"))
                assertEquals("D9", args.getString("monogram"))
                assertEquals(ttl, args.getString("ttl"))
                assertEquals(joinPolicy, args.getString("joinPolicy"))
                assertTrue(args.getBoolean("mesh"))
                // Locked teams must never advertise stealth mDNS.
                assertEquals(joinPolicy != "locked", args.getBoolean("stealth"))
            }
        }

        assertThrows(IllegalArgumentException::class.java) {
            TeamPolicyCatalog.createTeamArgs("Team", "", "invalid_ttl", "code_and_nearby", mesh = false, stealth = false)
        }
        assertThrows(IllegalArgumentException::class.java) {
            TeamPolicyCatalog.createTeamArgs("Team", "", "session", "invalid_policy", mesh = false, stealth = false)
        }
    }

    @Test
    fun teamsAutoAcceptPolicyUpdatesRequireConfirmationOnlyWhenRelaxingConsent() {
        // Same policy is a no-op.
        assertNull(TeamPolicyCatalog.policyCommand(TEAM_ID, "Design Ops", 3L, "ask_every_time", "ask_every_time"))
        // Invalid wire value is ignored.
        assertNull(TeamPolicyCatalog.policyCommand(TEAM_ID, "Design Ops", 3L, "ask_every_time", "unknown"))

        // Auto-accept under 10 MB requires explicit confirmation dialog.
        val under10 = requireNotNull(
            TeamPolicyCatalog.policyCommand(TEAM_ID, "Design Ops", 3L, "ask_every_time", "auto_accept_under_10mb")
        )
        assertEquals("policy", under10.operation)
        assertEquals(TEAM_ID, under10.args.getString("id"))
        assertEquals(3L, under10.args.getLong("epoch"))
        assertEquals("auto_accept_under_10mb", under10.args.getString("policy"))
        assertEquals("Auto-accept up to 10 MB", under10.confirm)

        // Auto-accept all requires explicit confirmation dialog.
        val acceptAll = requireNotNull(
            TeamPolicyCatalog.policyCommand(TEAM_ID, "Design Ops", 4L, "auto_accept_under_10mb", "auto_accept_all")
        )
        assertEquals("auto_accept_all", acceptAll.args.getString("policy"))
        assertEquals("Auto-accept all", acceptAll.confirm)

        // Tightening back to Ask every time applies immediately without an extra confirm dialog.
        val askEveryTime = requireNotNull(
            TeamPolicyCatalog.policyCommand(TEAM_ID, "Design Ops", 5L, "auto_accept_all", "ask_every_time")
        )
        assertEquals("ask_every_time", askEveryTime.args.getString("policy"))
        assertNull(askEveryTime.confirm)
    }

    // -------------------------------------------------------------------------
    // 2. Team Inbox Accept All / Subset / Save to Personal / Decline / Dismiss
    // -------------------------------------------------------------------------

    @Test
    fun teamInboxWireBuildsExactAcceptAllSubsetDeclinePromoteAndDismissPayloads() {
        val listPayload = JSONObject()
            .put("canPromote", true)
            .put(
                "offers",
                JSONArray().put(
                    JSONObject()
                        .put("id", DISPATCH_ID)
                        .put("teamId", TEAM_ID)
                        .put("team", "Design Ops")
                        .put("sender", "Maya")
                        .put("device", "Maya MacBook")
                        .put("time", 1_700_000_123_000L)
                        .put("expires", 1_700_003_723_000L)
                        .put("bytes", 2048L)
                        .put(
                            "items",
                            JSONArray()
                                .put(
                                    JSONObject()
                                        .put("id", ITEM_TEXT_ID)
                                        .put("kind", "Text")
                                        .put("bytes", 512L)
                                        .put("sensitive", false)
                                        .put("title", "Release checklist")
                                )
                                .put(
                                    JSONObject()
                                        .put("id", ITEM_SECRET_ID)
                                        .put("kind", "Text")
                                        .put("bytes", 1536L)
                                        .put("sensitive", true)
                                        .put("title", "")
                                )
                        )
                )
            )
            .put(
                "bundles",
                JSONArray().put(
                    JSONObject()
                        .put("id", DISPATCH_ID)
                        .put("teamId", TEAM_ID)
                        .put("team", "Design Ops")
                        .put("sender", "Maya")
                        .put("device", "Maya MacBook")
                        .put("time", 1_700_000_125_000L)
                        .put(
                            "items",
                            JSONArray()
                                .put(
                                    JSONObject()
                                        .put("id", ITEM_TEXT_ID)
                                        .put("kind", "Text")
                                        .put("bytes", 512L)
                                        .put("sensitive", false)
                                        .put("title", "Release checklist")
                                        .put("read", false)
                                        .put("saved", false)
                                )
                                .put(
                                    JSONObject()
                                        .put("id", ITEM_SECRET_ID)
                                        .put("kind", "Text")
                                        .put("bytes", 1536L)
                                        .put("sensitive", true)
                                        .put("title", "")
                                        .put("read", true)
                                        .put("saved", false)
                                )
                        )
                )
            )

        val snapshot = TeamInboxWire.parseSnapshot(listPayload)
        assertTrue(snapshot.canPromote)
        assertEquals(1, snapshot.offers.size)
        assertEquals(1, snapshot.bundles.size)

        val offer = snapshot.offers.single()
        assertEquals(2, offer.items.size)
        assertEquals("Release checklist", offer.items[0].title)
        assertEquals("Sensitive item", offer.items[1].title)

        // Accept All
        val acceptAllArgs = TeamInboxWire.respondArgs(offer, setOf(ITEM_TEXT_ID, ITEM_SECRET_ID))
        assertEquals("accept", acceptAllArgs.getString("action"))
        assertEquals(DISPATCH_ID, acceptAllArgs.getString("dispatchId"))
        assertEquals(TEAM_ID, acceptAllArgs.getString("teamId"))
        assertEquals(1_700_000_123_000L, acceptAllArgs.getLong("offeredAt"))
        assertEquals(2, acceptAllArgs.getJSONArray("itemIds").length())

        // Accept Subset
        val acceptSubsetArgs = TeamInboxWire.respondArgs(offer, setOf(ITEM_TEXT_ID))
        assertEquals("accept", acceptSubsetArgs.getString("action"))
        val subsetIds = acceptSubsetArgs.getJSONArray("itemIds")
        assertEquals(1, subsetIds.length())
        assertEquals(ITEM_TEXT_ID, subsetIds.getString(0))

        // Decline
        val declineArgs = TeamInboxWire.respondArgs(offer, null)
        assertEquals("decline", declineArgs.getString("action"))
        assertEquals(0, declineArgs.getJSONArray("itemIds").length())

        // Save to Personal (normal + sensitive reveal flag)
        val bundle = snapshot.bundles.single()
        val promoteNormal = TeamInboxWire.promoteArgs(bundle, bundle.items[0])
        assertEquals(DISPATCH_ID, promoteNormal.getString("dispatchId"))
        assertEquals(TEAM_ID, promoteNormal.getString("teamId"))
        assertEquals(ITEM_TEXT_ID, promoteNormal.getString("itemId"))
        assertTrue(promoteNormal.getBoolean("consent"))
        assertFalse(promoteNormal.getBoolean("reveal"))

        val promoteSensitive = TeamInboxWire.promoteArgs(bundle, bundle.items[1])
        assertTrue(promoteSensitive.getBoolean("consent"))
        assertTrue(promoteSensitive.getBoolean("reveal"))

        // Dismiss from Inbox
        val dismissArgs = TeamInboxWire.dismissArgs(bundle, bundle.items[0])
        assertEquals(DISPATCH_ID, dismissArgs.getString("dispatchId"))
        assertEquals(ITEM_TEXT_ID, dismissArgs.getString("itemId"))

        // Delivery identity matching
        val sameOffer = Delivery(listPayload.getJSONArray("offers").getJSONObject(0))
        assertTrue(offer.matches(sameOffer))
        assertFalse(offer.matches(bundle))

        // History status formatting
        val historyPayload = JSONObject().put(
            "history",
            JSONArray()
                .put(historyRow("accepted_verified"))
                .put(historyRow("streaming"))
                .put(historyRow("awaiting_consent"))
                .put(historyRow("declined"))
        )
        val history = TeamInboxWire.parseSnapshot(historyPayload).history
        assertEquals(listOf("Received", "Receiving", "Awaiting consent", "Declined"), history.map { it.status })
    }

    // -------------------------------------------------------------------------
    // 3. Navigation & Deep-Link Routing (Notification Taps + Shortcuts + Quick Shelf)
    // -------------------------------------------------------------------------

    @Test
    fun notificationAndShortcutIntentsRouteCleanlyToTeamsInboxAndPrimaryTabs() {
        val context = RuntimeEnvironment.getApplication()

        // Incoming Team Arrival Offer notification -> Team Inbox
        val teamOfferIntent = Intent(context, MainActivity::class.java).apply {
            putExtra(UniSyncForegroundService.EXTRA_OPEN_TAB, "inbox")
        }
        assertEquals(
            RequestedTabRoute(AppTab.CLIPBOARD, workspacePage = WorkspacePage.INBOX, openCodes = false),
            resolveRequestedTab(teamOfferIntent.getStringExtra(UniSyncForegroundService.EXTRA_OPEN_TAB))
        )
        assertEquals(
            RequestedTabRoute(AppTab.CLIPBOARD, workspacePage = WorkspacePage.INBOX, openCodes = false),
            resolveRequestedTab("team_inbox")
        )

        // Teams & Members and Send to Team deep links
        assertEquals(
            RequestedTabRoute(AppTab.CLIPBOARD, workspacePage = WorkspacePage.MEMBERS),
            resolveRequestedTab("teams")
        )
        assertEquals(
            RequestedTabRoute(AppTab.CLIPBOARD, workspacePage = WorkspacePage.DISPATCH),
            resolveRequestedTab("dispatch")
        )

        // Launcher shortcuts
        assertEquals(RequestedTabRoute(AppTab.CIRCLE, openScanner = true), resolveRequestedTab("scan"))
        assertEquals(RequestedTabRoute(AppTab.CLIPBOARD, workspacePage = WorkspacePage.SHELF), resolveRequestedTab("shelf"))
        assertEquals(RequestedTabRoute(AppTab.CLIPBOARD, workspacePage = WorkspacePage.STACK), resolveRequestedTab("stack"))

        // Direct notification tabs clear workspacePage (workspacePage = null)
        assertEquals(RequestedTabRoute(AppTab.SEND), resolveRequestedTab(UniSyncForegroundService.TAB_SEND))
        assertEquals(RequestedTabRoute(AppTab.CIRCLE), resolveRequestedTab(UniSyncForegroundService.TAB_CIRCLE))
        assertEquals(RequestedTabRoute(AppTab.CAPTURE), resolveRequestedTab(UniSyncForegroundService.TAB_CAPTURE))
        assertEquals(
            RequestedTabRoute(AppTab.CLIPBOARD, workspacePage = null, openCodes = true),
            resolveRequestedTab(UniSyncForegroundService.TAB_CODES)
        )
        assertNull(resolveRequestedTab(null))
        assertNull(resolveRequestedTab("nonexistent_tab"))

        // Dock highlight stays consistent
        assertEquals(DockTab.CODES, dockTabFor(AppTab.CLIPBOARD, ClipFilter.CODES))
        assertEquals(DockTab.TRANSFERS, dockTabFor(AppTab.SEND, ClipFilter.ALL))
        assertEquals(DockTab.SETTINGS, dockTabFor(AppTab.CAPTURE, ClipFilter.ALL))

        // Quick Shelf pinned previews exclude OTP items to preserve dedicated privacy controls
        val pinnedText = samplePasteItem(id = ITEM_TEXT_ID, previewText = "Pinned note", isPinned = true)
        val pinnedOtp = samplePasteItem(
            id = ITEM_OTP_ID,
            previewText = "482910",
            isPinned = true,
            otpInfo = OtpInfo("482910", "482910", "GitHub", channel = OtpChannel.SMS, confidence = 99),
            smartLens = SmartLens.CODES
        )
        assertEquals(listOf(pinnedText), quickShelfPreviews(listOf(pinnedText, pinnedOtp)))
    }

    // -------------------------------------------------------------------------
    // 4. Clipboard Actions (Smart Lens, Pin, Edit, Tag, Delete+Undo, Keep Offline)
    //    & OTP Copy-Only vs Copy-&-Burn, Burn, Dismiss
    // -------------------------------------------------------------------------

    @Test
    fun clipboardActionsAndOtpCopyOnlyVsCopyAndBurnExecuteAccurately() = runBlocking {
        val calls = mutableListOf<Pair<String, JSONObject>>()
        val writes = mutableListOf<Triple<String, String?, Boolean>>()
        val feedback = mutableListOf<Pair<String, Boolean>>()
        val now = System.currentTimeMillis()

        val transport = ShelfWorkspaceTransport { op, args ->
            calls.add(op to JSONObject(args.toString()))
            when (op) {
                "shelf.state" -> JSONObject()
                    .put("local_device_id", DEV_SELF)
                    .put("active_team_circles_count", 1)
                    .put("unread_team_inbox_count", 2)
                    .put(
                        "devices",
                        JSONArray()
                            .put(
                                JSONObject()
                                    .put("device_id", DEV_SELF)
                                    .put("display_name", "This Phone")
                                    .put("platform", "Android")
                                    .put("is_self", true)
                                    .put("online", true)
                                    .put("clip_count", 2)
                            )
                            .put(
                                JSONObject()
                                    .put("device_id", DEV_PEER)
                                    .put("display_name", "PraBookPro")
                                    .put("platform", "macOS")
                                    .put("is_self", false)
                                    .put("online", true)
                                    .put("clip_count", 1)
                            )
                    )
                    .put(
                        "spaces",
                        JSONObject()
                            .put("enabled", false)
                            .put("active_scope", "both")
                            .put("effective_scope", "both")
                            .put("work_safe", false)
                    )
                "teams.list" -> JSONObject().put("teams", JSONArray())
                "shelf.query" -> JSONObject()
                    .put("tab", args.optString("tab", TAB_ALL))
                    .put("tab_kind", "all")
                    .put("query", args.optString("query", ""))
                    .put("type_filter", args.optString("type_filter", "all"))
                    .put("spaces_enabled", false)
                    .put("work_safe", false)
                    .put("effective_space", "both")
                    .put(
                        "items",
                        JSONArray()
                            .put(
                                JSONObject()
                                    .put("id", ITEM_TEXT_ID)
                                    .put("origin_device_id", DEV_SELF)
                                    .put("origin_device_name", "This Phone")
                                    .put("primary_type", "Text")
                                    .put("preview_text", "Meeting notes")
                                    .put("updated_ms", now)
                                    .put("total_size_bytes", 13L)
                                    .put("blob_cached", true)
                                    .put("is_pinned", false)
                                    .put("space_id", "personal")
                            )
                            .put(
                                JSONObject()
                                    .put("id", ITEM_OTP_ID)
                                    .put("origin_device_id", DEV_PEER)
                                    .put("origin_device_name", "PraBookPro")
                                    .put("primary_type", "Text")
                                    .put("preview_text", "482910")
                                    .put("updated_ms", now)
                                    .put("expires_at_ms", now + 180_000L)
                                    .put("total_size_bytes", 6L)
                                    .put("blob_cached", true)
                                    .put("is_pinned", false)
                                    .put("space_id", "personal")
                                    .put("smart_lens", "codes")
                                    .put(
                                        "otp_info",
                                        JSONObject()
                                            .put("code", "482910")
                                            .put("normalized_code", "482910")
                                            .put("service_name", "GitHub")
                                            .put("channel", "sms")
                                            .put("confidence", 99)
                                    )
                            )
                    )
                    .put("total_hits", 2)
                    .put("tab_hits", 2)
                "shelf.clip.pin" -> JSONObject()
                    .put("pinned", args.getBoolean("pinned"))
                    .put("changed_count", 1)
                    .put("updated_ids", JSONArray().put(ITEM_TEXT_ID))
                    .put("pinned_count", if (args.getBoolean("pinned")) 1 else 0)
                "shelf.clip.copy" -> JSONObject()
                    .put("copied", true)
                    .put("item_id", args.getString("item_id"))
                    .put("mode", args.optString("mode", "default"))
                    .put("text", if (args.getString("item_id") == ITEM_OTP_ID) "482910" else "Meeting notes")
                    .put("sensitive", args.getString("item_id") == ITEM_OTP_ID)
                    .put("promoted", args.optBoolean("promote", true))
                    .put("burned", false)
                "shelf.clip.action" -> JSONObject()
                    .put("ok", true)
                    .put("action", args.getString("action"))
                    .put("affected_count", 1)
                    .put("item_ids", JSONArray().put(args.optString("item_id", ITEM_TEXT_ID)))
                    .put("undo_revisions", JSONObject().put(ITEM_TEXT_ID, JSONObject().put("revision", 99)))
                else -> JSONObject()
            }
        }

        val controller = QuickShelfController(
            transport = transport,
            clipboardWriter = { text, html, sensitive -> writes.add(Triple(text, html, sensitive)) },
            onFeedback = { msg, err -> feedback.add(msg to err) }
        )
        controller.loadInitial()

        val textClip = controller.uiState.value.visibleClips.first { it.id == ITEM_TEXT_ID }
        val otpClip = controller.uiState.value.visibleClips.first { it.id == ITEM_OTP_ID }

        // Smart Lens / Type filter + tab switches
        controller.setTypeFilter(ShelfTypeFilter.CODE)
        assertEquals(ShelfTypeFilter.CODE, controller.uiState.value.typeFilter)
        controller.selectTab(TAB_PINNED)
        assertEquals(TAB_PINNED, controller.uiState.value.activeTab)
        controller.selectTab(TAB_TEAM)
        assertTrue(controller.uiState.value.isTeamView)
        controller.selectTab(TAB_ALL)
        controller.resetFilters()
        assertEquals(ShelfTypeFilter.ALL, controller.uiState.value.typeFilter)

        // Pin, Edit, Tags, Keep Offline
        val pinResp = controller.togglePinClip(textClip)
        assertEquals(true, pinResp?.pinned)

        controller.editClipText(textClip.id, "Updated meeting notes")
        val editCall = calls.last { it.first == "shelf.clip.action" && it.second.getString("action") == "edit_text" }
        assertEquals("Updated meeting notes", editCall.second.getString("text"))

        controller.setClipTags(textClip.id, listOf(" work ", "urgent", "work", ""))
        val tagCall = calls.last { it.first == "shelf.clip.action" && it.second.getString("action") == "set_tags" }
        assertEquals(JSONArray(listOf("work", "urgent")).toString(), tagCall.second.getJSONArray("tags").toString())

        controller.keepClipOffline(textClip.id)
        assertTrue(calls.any { it.first == "shelf.clip.action" && it.second.getString("action") == "keep_offline" })

        // Delete + Undo restore round-trip
        controller.deleteClips(listOf(textClip.id), localOnly = true)
        assertEquals(listOf(ITEM_TEXT_ID), controller.uiState.value.lastDeletedClipIds)
        controller.restoreDeletedClips()
        assertTrue(controller.uiState.value.lastDeletedClipIds.isEmpty())
        assertTrue(calls.any { it.first == "shelf.clip.action" && it.second.getString("action") == "undo_delete" &&
            it.second.getJSONObject("undo_revision").getInt("revision") == 99 })

        // OTP "Copy only" (burnOtp = false): copies sensitively, NEVER invokes burn_otp!
        calls.clear()
        writes.clear()
        val copyOnly = controller.copyClip(otpClip, mode = ShelfCopyMode.DEFAULT, burnOtp = false)
        assertNotNull(copyOnly)
        assertEquals(Triple("482910", null, true), writes.single())
        val copyOnlyReq = calls.single { it.first == "shelf.clip.copy" }.second
        assertFalse(copyOnlyReq.getBoolean("burn_otp"))
        assertTrue(calls.any { it.first == "shelf.clip.action" && it.second.optString("action") == "mark_otp_used" })
        assertTrue(calls.none { it.first == "shelf.clip.action" && it.second.optString("action") == "burn_otp" })

        // OTP "Copy and delete" (burnOtp = true): copies sensitively AND burns across the Circle!
        calls.clear()
        writes.clear()
        val copyAndBurn = controller.copyClip(otpClip, mode = ShelfCopyMode.DEFAULT, burnOtp = true)
        assertEquals(true, copyAndBurn?.burned)
        assertEquals(Triple("482910", null, true), writes.single())
        assertTrue(calls.any { it.first == "shelf.clip.action" && it.second.optString("action") == "burn_otp" })

        // OTP Burn & Dismiss (with and without sender suppression)
        controller.burnOtp(otpClip.id)
        assertEquals("Verification code deleted" to false, feedback.last())

        controller.dismissOtp(otpClip.id, suppressSender = true)
        val dismissMute = calls.last { it.first == "shelf.clip.action" && it.second.getString("action") == "dismiss_otp" }
        assertTrue(dismissMute.second.getBoolean("suppress_sender"))

        controller.dismissOtp(otpClip.id, suppressSender = false)
        val dismissKeep = calls.last { it.first == "shelf.clip.action" && it.second.getString("action") == "dismiss_otp" }
        assertFalse(dismissKeep.second.getBoolean("suppress_sender"))

        // Work Safe spaces wire enums match Rust values
        assertEquals("Personal", ShelfSpaceId.PERSONAL.label)
        assertEquals("work", ShelfSpaceScope.WORK.wireValue)
    }

    @Test
    fun pendingDeletesWindowAndClipPromotionMaintainCanonicalFeedOrder() {
        val engineDelete = PendingDeletes.engineDelete
        val engineRestore = PendingDeletes.engineRestore
        PendingDeletes.engineRestore = { _, _ -> true }
        PendingDeletes.engineDelete = { _, _, _, _ -> JSONObject() }
        try {
            PendingDeletes.schedule(ITEM_TEXT_ID, localOnly = true)
            assertTrue(ITEM_TEXT_ID in PendingDeletes.pending.value)
            PendingDeletes.undo(ITEM_TEXT_ID)
            assertFalse(ITEM_TEXT_ID in PendingDeletes.pending.value)

            PendingDeletes.schedule(ITEM_TEXT_ID, localOnly = false)
            PendingDeletes.schedule(ITEM_SECRET_ID, localOnly = false)
            assertEquals(2, PendingDeletes.pending.value.size)
            PendingDeletes.undoAll()
            assertTrue(PendingDeletes.pending.value.isEmpty())

            // A removal the engine refuses must not leave the clip hidden.
            PendingDeletes.engineDelete = { _, _, _, _ -> null }
            PendingDeletes.schedule(ITEM_TEXT_ID, localOnly = false)
            val deadline = System.nanoTime() + 5_000_000_000L
            while (PendingDeletes.pending.value.isNotEmpty() && System.nanoTime() < deadline) Thread.sleep(10)
            assertTrue(PendingDeletes.pending.value.isEmpty())
        } finally {
            PendingDeletes.undoAll()
            PendingDeletes.engineDelete = engineDelete
            PendingDeletes.engineRestore = engineRestore
        }

        val pinned = samplePasteItem(id = "p1", previewText = "Pinned", updatedMs = 1_000L, isPinned = true)
        val older = samplePasteItem(id = "c1", previewText = "Older", updatedMs = 2_000L)
        val newer = samplePasteItem(id = "c2", previewText = "Newer", updatedMs = 3_000L)
        val promotedOlder = older.copy(updatedMs = 5_000L)
        val reordered = promotePasteItemInList(listOf(pinned, newer, older), promotedOlder)
        assertEquals(listOf("p1", "c1", "c2"), reordered.map { it.id })
    }

    // -------------------------------------------------------------------------
    // 5. Direct File Transfer Action Outcome & Migration Error Handling Fixes
    // -------------------------------------------------------------------------

    @Test
    fun transferActionOutcomeSurfacesNativeErrorsAndFallbackCleanly() {
        assertEquals(
            true to "Transfer accepted",
            parseTransferActionOutcome(JSONObject().put("ok", true), "Transfer accepted", "Fallback")
        )
        assertEquals(
            false to "Transfer already declined",
            parseTransferActionOutcome(
                JSONObject().put("ok", false).put("error", "Transfer already declined"),
                "Transfer accepted",
                "Fallback"
            )
        )
        assertEquals(
            false to "Couldn't cancel transfer",
            parseTransferActionOutcome(
                JSONObject().put("ok", false).put("error", "null"),
                "Transfer cancelled",
                "Couldn't cancel transfer"
            )
        )
        assertEquals(
            false to "Couldn't decline transfer",
            parseTransferActionOutcome(null, "Transfer declined", "Couldn't decline transfer")
        )
    }

    @Test
    fun migrationModelRecordsAndClearsPickerUnavailableError() {
        val model = AndroidMigrationModel()
        assertNull(model.error)
        model.reportError("No file picker is available on this device.")
        assertEquals("No file picker is available on this device.", model.error)
        model.clearError()
        assertNull(model.error)
    }

    private fun historyRow(status: String) = JSONObject()
        .put("id", DISPATCH_ID)
        .put("teamId", TEAM_ID)
        .put("team", "Design Ops")
        .put("sender", "Maya")
        .put("device", "Maya MacBook")
        .put("time", 1_700_000_000_000L)
        .put("status", status)
        .put("count", 2)
        .put("accepted", if (status == "accepted_verified") 2 else 0)
        .put("bytes", 1024L)

    private fun samplePasteItem(
        id: String,
        previewText: String,
        updatedMs: Long = 1_700_000_000_000L,
        isPinned: Boolean = false,
        otpInfo: OtpInfo? = null,
        smartLens: SmartLens? = null
    ) = PasteItem(
        id = id,
        originDeviceId = DEV_SELF,
        originDeviceName = "This Phone",
        updatedMs = updatedMs,
        primaryType = "PlainText",
        previewText = previewText,
        sourceAppName = "UniSync",
        isCodeSnippet = false,
        codeLanguage = null,
        isPinned = isPinned,
        tags = emptyList(),
        totalSizeBytes = previewText.length.toLong(),
        fileName = null,
        blobCached = true,
        otpInfo = otpInfo,
        smartLens = smartLens
    )
}
