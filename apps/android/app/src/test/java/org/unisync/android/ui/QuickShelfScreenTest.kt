package org.unisync.android.ui

import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.launch
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.yield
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
import org.unisync.android.nativebridge.DetectedEntityKind
import org.unisync.android.nativebridge.OtpChannel
import org.unisync.android.nativebridge.SmartLens
import org.unisync.android.ui.screens.ShelfPatchField
import org.unisync.android.ui.screens.QuickShelfCodec
import org.unisync.android.ui.screens.QuickShelfController
import org.unisync.android.ui.screens.ShelfCopyMode
import org.unisync.android.ui.screens.ShelfDevicePrefPatch
import org.unisync.android.ui.screens.ShelfDeviceSpaceRole
import org.unisync.android.ui.screens.ShelfQueryTabKind
import org.unisync.android.ui.screens.ShelfSpaceId
import org.unisync.android.ui.screens.ShelfSpaceScope
import org.unisync.android.ui.screens.ShelfTabKind
import org.unisync.android.ui.screens.ShelfTypeFilter
import org.unisync.android.ui.screens.ShelfWorkspaceTransport
import org.unisync.android.ui.screens.TAB_ALL
import org.unisync.android.ui.screens.TAB_PINNED
import org.unisync.android.ui.screens.TAB_TEAM
import org.unisync.android.ui.screens.defaultShelfColorSlot
import org.unisync.android.ui.screens.resolveShelfDeviceTint

/**
 * Synthetic unit tests for Quick Shelf & Device Tabs (PRO-81).
 * Uses strictly synthetic hex IDs, fake workspace transport, and an in-memory clipboard spy
 * (no real Android ClipboardManager, no telemetry, no private data).
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class QuickShelfScreenTest {

    companion object {
        private const val DEV_SELF = "11111111111111111111111111111111"
        private const val DEV_WORKSTATION = "22222222222222222222222222222222"
        private const val DEV_PERSONAL_TABLET = "33333333333333333333333333333333"
        private const val DEV_ARCHIVED = "44444444444444444444444444444444"
        private const val DEV_TEAM_A = "aaaa1111bbbb2222cccc3333dddd4444"
        private const val DEV_TEAM_B = "eeee5555ffff66667777888899990000"
        private const val TEAM_ID = "99998888777766665555444433332222"
        private const val MEMBER_ID = "1234567890abcdef1234567890abcdef"
        private const val CLIP_WORK_TEXT = "00000000-0000-4000-8000-000000000001"
        private const val CLIP_PERSONAL_URL = "00000000-0000-4000-8000-000000000002"
        private const val CLIP_OTP = "00000000-0000-4000-8000-000000000003"
        private const val CLIP_PAGE_2 = "00000000-0000-4000-8000-000000000004"
        private const val CLIP_BRIDGED_ACTIVE = "00000000-0000-4000-8000-000000000005"
        private const val CLIP_BRIDGED_EXPIRED = "00000000-0000-4000-8000-000000000006"
        private const val CLIP_RESTORED_WORK = "00000000-0000-4000-8000-000000000007"
        private const val TEAM_ITEM_1 = "10000000-0000-4000-8000-000000000010"
        private const val TEAM_ITEM_2 = "10000000-0000-4000-8000-000000000011"
        private const val DISPATCH_1 = "20000000-0000-4000-8000-000000000020"
    }

    private data class RecordedCall(val operation: String, val args: JSONObject)
    private data class ClipboardWrite(val text: String, val html: String?, val sensitive: Boolean)

    private class FakeTransport(
        private val handler: suspend (operation: String, args: JSONObject) -> JSONObject
    ) : ShelfWorkspaceTransport {
        val calls = mutableListOf<RecordedCall>()

        override suspend fun request(operation: String, args: JSONObject): JSONObject {
            calls.add(RecordedCall(operation, JSONObject(args.toString())))
            return handler(operation, args)
        }
    }

    // -------------------------------------------------------------------------
    // 1. JSON Request / Response Codecs
    // -------------------------------------------------------------------------

    @Test
    fun codecsEncodeAndParseFullShelfSchemasAccurately() {
        // shelf.query request encoding
        val queryArgs = QuickShelfCodec.encodeQueryArgs(
            tab = DEV_WORKSTATION,
            query = "@workstation token",
            typeFilter = ShelfTypeFilter.CODE,
            smartLens = SmartLens.DEV_DESIGN,
            tag = "sprint",
            pinnedOnly = true,
            spaceScope = ShelfSpaceScope.WORK,
            sortOrder = "pinned_first",
            limit = 40,
            cursor = "cur-1",
            includeHits = true,
            includeTeamInbox = false
        )
        assertEquals(DEV_WORKSTATION, queryArgs.getString("tab"))
        assertEquals("@workstation token", queryArgs.getString("query"))
        assertEquals("code", queryArgs.getString("type_filter"))
        assertEquals("dev_design", queryArgs.getString("smart_lens"))
        assertEquals("sprint", queryArgs.getString("tag"))
        assertTrue(queryArgs.getBoolean("pinned_only"))
        assertEquals("work", queryArgs.getString("space_scope"))
        assertEquals("pinned_first", queryArgs.getString("sort_order"))
        assertEquals(40, queryArgs.getInt("limit"))
        assertEquals("cur-1", queryArgs.getString("cursor"))
        assertTrue(queryArgs.getBoolean("include_hits"))
        assertFalse(queryArgs.getBoolean("include_team_inbox"))

        // shelf.prefs.set_device tri-state ShelfPatchField encoding: omitted vs null vs value
        val patchArgs = QuickShelfCodec.encodeSetDevicePrefArgs(
            ShelfDevicePrefPatch(
                deviceId = DEV_WORKSTATION.uppercase(),
                localAlias = ShelfPatchField.Value(null),
                colorSlot = ShelfPatchField.Value(3),
                isPinnedTab = ShelfPatchField.Value(true),
                pinOrder = ShelfPatchField.Unchanged,
                isHidden = ShelfPatchField.Unchanged,
                orderIndex = ShelfPatchField.Value(0),
                renameSelf = false
            )
        )
        assertEquals(DEV_WORKSTATION, patchArgs.getString("device_id"))
        assertTrue(patchArgs.has("local_alias"))
        assertTrue(patchArgs.isNull("local_alias"))
        assertEquals(3, patchArgs.getInt("color_slot"))
        assertTrue(patchArgs.getBoolean("is_pinned_tab"))
        assertFalse(patchArgs.has("pin_order"))
        assertFalse(patchArgs.has("is_hidden"))
        assertEquals(0, patchArgs.getInt("order_index"))
        assertFalse(patchArgs.has("rename_self"))

        // ShelfClip parsing (including data-URL thumbnail stripping, OTP, color, file entries, Spaces)
        val rawClip = sampleClipJson(
            id = CLIP_OTP,
            originDeviceId = DEV_WORKSTATION,
            originDeviceName = "Desk Rig",
            primaryType = "Image",
            previewText = "654321",
            spaceId = "work",
            isBridged = true,
            bridgedExpiresAtMs = 1_700_000_900_000L,
            includeOtp = true,
            includeColor = true,
            thumbnailB64 = "data:image/png;base64,QUJDRA=="
        )
        val clip = QuickShelfCodec.parseShelfClip(rawClip)
        assertEquals(CLIP_OTP, clip.id)
        assertEquals(DEV_WORKSTATION, clip.pasteItem.originDeviceId)
        assertEquals(ShelfSpaceId.WORK, clip.spaceId)
        assertTrue(clip.isBridged)
        assertEquals(1_700_000_900_000L, clip.bridgedExpiresAtMs)
        assertEquals("QUJDRA==", clip.pasteItem.thumbnailB64)
        assertEquals(SmartLens.CODES, clip.pasteItem.smartLens)
        assertEquals(OtpChannel.SMS, clip.pasteItem.otpInfo?.channel)
        assertEquals("654321", clip.pasteItem.otpInfo?.normalizedCode)
        assertEquals("#8EA0FF", clip.colorInfo?.hex)
        assertEquals(1, clip.fileEntries.size)
        assertEquals("docs/spec.txt", clip.fileEntries[0].relativePath)
        assertEquals(1, clip.pasteItem.detectedEntities.size)
        assertEquals(DetectedEntityKind.OTP, clip.pasteItem.detectedEntities[0].kind)

        // TeamInboxItem parsing including sender_device_id from addendum #10
        val teamItem = QuickShelfCodec.parseTeamInboxItem(sampleTeamInboxItemJson(TEAM_ITEM_1, DEV_TEAM_A))
        assertEquals(TEAM_ITEM_1, teamItem.teamItemId)
        assertEquals(DEV_TEAM_A, teamItem.senderDeviceId)
        assertEquals("Engineering", teamItem.teamCircleName)
        assertEquals("EN", teamItem.teamCircleMonogram)
        assertTrue(teamItem.markedSensitive)
        assertFalse(teamItem.isRead)

        // Deterministic tint slot & light/dark resolution
        val slot = defaultShelfColorSlot(DEV_TEAM_A)
        assertTrue(slot in 0..7)
        assertEquals(slot, defaultShelfColorSlot(DEV_TEAM_A))
        assertEquals(4, defaultShelfColorSlot(DEV_TEAM_A, overrideSlot = 4))
        assertNotNull(resolveShelfDeviceTint(slot, isDark = true))
        assertNotNull(resolveShelfDeviceTint(slot, isDark = false))
    }

    // -------------------------------------------------------------------------
    // 2. `teams.list` Real Hex ID Merging & Deduplication + Spaces Visibility
    // -------------------------------------------------------------------------

    @Test
    fun teamsListHexIdsMergeDeduplicateAndRespectSpacesVisibility() {
        val teamsJson = JSONObject().put(
            "teams",
            JSONArray().put(
                JSONObject()
                    .put("id", TEAM_ID.uppercase())
                    .put("name", "Core Platform")
                    .put(
                        "members",
                        JSONArray().put(
                            JSONObject()
                                .put("id", MEMBER_ID)
                                .put("name", "Alex Rivera")
                                .put(
                                    "devices",
                                    JSONArray()
                                        // Self device appears in teams.list -> must NOT duplicate!
                                        .put(JSONObject().put("id", DEV_SELF).put("name", "My Phone").put("online", true))
                                        // Existing personal circle device -> must NOT duplicate!
                                        .put(JSONObject().put("id", DEV_WORKSTATION).put("name", "Desk Rig").put("online", true))
                                        // Existing team_device from shelf.state -> updates online to true
                                        .put(JSONObject().put("id", DEV_TEAM_A.uppercase()).put("name", "Alex Laptop").put("online", true))
                                        // Brand-new team device only in teams.list -> synthesized cleanly
                                        .put(JSONObject().put("id", DEV_TEAM_B).put("name", "Alex Mini").put("online", false))
                                )
                        )
                    )
            )
        )

        val teams = QuickShelfCodec.parseTeamsList(teamsJson)
        assertEquals(1, teams.size)
        assertEquals(TEAM_ID, teams[0].id)
        assertEquals(4, teams[0].members[0].devices.size)

        // Case A: Spaces enabled in WORK scope -> work + dual personal devices AND merged team devices visible; personal-only hidden
        val workState = QuickShelfCodec.parseStateResponse(
            sampleStateJson(
                spacesEnabled = true,
                activeScope = "work",
                workSafe = false,
                teamDevices = listOf(
                    sampleTeamDeviceTabJson(DEV_TEAM_A, "Alex Laptop", online = false, inboxItemCount = 3)
                )
            )
        )
        val workResolved = QuickShelfCodec.buildOrderedDeviceTabs(workState, teams)
        val visibleIds = workResolved.visibleTabs.map { it.deviceId }
        assertTrue(DEV_SELF in visibleIds)
        assertTrue(DEV_WORKSTATION in visibleIds)
        assertFalse("Personal-only tablet must be excluded in Work scope", DEV_PERSONAL_TABLET in visibleIds)
        assertTrue(DEV_TEAM_A in visibleIds)
        assertTrue(DEV_TEAM_B in visibleIds)
        // Verify no duplicate IDs
        assertEquals(visibleIds.distinct().size, visibleIds.size)
        // Verify live online status reconciliation & preserved inbox count on DEV_TEAM_A
        val mergedTeamA = workResolved.byId.getValue(DEV_TEAM_A)
        assertEquals(ShelfTabKind.TEAM, mergedTeamA.tabKind)
        assertTrue("teams.list online=true reconciles stale offline state", mergedTeamA.online)
        assertEquals(3, mergedTeamA.inboxItemCount)
        assertEquals("Core Platform", mergedTeamA.teamName)
        // Verify synthesized DEV_TEAM_B from teams.list
        val mergedTeamB = workResolved.byId.getValue(DEV_TEAM_B)
        assertEquals(ShelfTabKind.TEAM, mergedTeamB.tabKind)
        assertFalse(mergedTeamB.online)
        assertEquals("CP", mergedTeamB.teamMonogram)
        assertEquals("Alex Rivera", mergedTeamB.memberName)
        assertTrue(workResolved.showTeamInboxTab)

        // Case B: Spaces enabled in PERSONAL scope (contract addendum #10):
        // team_devices are hidden from device strip, personal-only tablet IS visible,
        // work-only workstation is hidden, while quarantined Team Inbox stays accessible!
        val personalState = QuickShelfCodec.parseStateResponse(
            sampleStateJson(
                spacesEnabled = true,
                activeScope = "personal",
                workSafe = false,
                teamDevices = listOf(sampleTeamDeviceTabJson(DEV_TEAM_A, "Alex Laptop", online = true))
            )
        )
        val personalResolved = QuickShelfCodec.buildOrderedDeviceTabs(personalState, teams)
        val personalVisibleIds = personalResolved.visibleTabs.map { it.deviceId }
        assertTrue(DEV_SELF in personalVisibleIds)
        assertTrue(DEV_PERSONAL_TABLET in personalVisibleIds)
        assertFalse("Work-only workstation must be hidden in Personal scope", DEV_WORKSTATION in personalVisibleIds)
        assertFalse("Team device tabs must be hidden in Personal scope", DEV_TEAM_A in personalVisibleIds)
        assertFalse("Team device tabs must be hidden in Personal scope", DEV_TEAM_B in personalVisibleIds)
        assertTrue("Quarantined Team Inbox remains accessible in Personal scope", personalResolved.showTeamInboxTab)
    }

    // -------------------------------------------------------------------------
    // 3. Tab Preferences Ordering, Hide/Show, Pin, Default Tab & Reset
    // -------------------------------------------------------------------------

    @Test
    fun tabPreferencesControlOrderVisibilityDefaultAndReset() = runBlocking {
        var currentPrefs = JSONObject()
            .put("default_tab", DEV_WORKSTATION)
            .put("tab_order", JSONArray(listOf(DEV_WORKSTATION, DEV_SELF)))
            .put("hidden_device_ids", JSONArray(listOf(DEV_PERSONAL_TABLET)))
            .put(
                "device_prefs",
                JSONArray().put(
                    JSONObject()
                        .put("device_id", DEV_WORKSTATION)
                        .put("local_alias", "Studio Box")
                        .put("color_slot", 2)
                        .put("is_pinned_tab", true)
                        .put("pin_order", 0)
                        .put("is_hidden", false)
                        .put("order_index", 0)
                        .put("updated_at_ms", 1_700_000_000_000L)
                )
            )

        val transport = FakeTransport { op, args ->
            when (op) {
                "shelf.state" -> sampleStateJson(spacesEnabled = false, prefs = currentPrefs)
                "teams.list" -> JSONObject().put("teams", JSONArray())
                "shelf.query" -> sampleQueryJson(
                    tab = args.optString("tab", TAB_ALL),
                    items = listOf(sampleClipJson(CLIP_WORK_TEXT, DEV_WORKSTATION, "Desk Rig"))
                )
                "shelf.prefs.get" -> currentPrefs
                "shelf.prefs.save" -> {
                    if (args.has("default_tab")) currentPrefs.put("default_tab", args.getString("default_tab"))
                    if (args.has("tab_order")) currentPrefs.put("tab_order", args.getJSONArray("tab_order"))
                    if (args.has("hidden_device_ids")) {
                        currentPrefs.put("hidden_device_ids", args.getJSONArray("hidden_device_ids"))
                    }
                    JSONObject().put("saved", true).put("prefs", currentPrefs)
                }
                "shelf.prefs.set_device" -> {
                    val devId = args.getString("device_id")
                    if (args.optBoolean("is_hidden", false)) {
                        currentPrefs.put("hidden_device_ids", JSONArray(listOf(DEV_PERSONAL_TABLET, devId)))
                    }
                    JSONObject()
                        .put("updated", true)
                        .put("device_pref", JSONObject().put("device_id", devId).put("is_hidden", args.optBoolean("is_hidden", false)))
                        .put("prefs", currentPrefs)
                }
                "shelf.prefs.reset" -> {
                    currentPrefs = JSONObject()
                        .put("default_tab", TAB_ALL)
                        .put("tab_order", JSONArray())
                        .put("hidden_device_ids", JSONArray())
                        .put("device_prefs", JSONArray())
                    JSONObject().put("reset", true).put("prefs", currentPrefs)
                }
                else -> JSONObject()
            }
        }

        val controller = QuickShelfController(transport = transport)
        controller.loadInitial(applyDefaultTab = true)

        val loaded = controller.uiState.value
        assertEquals("Initial load should honor default_tab", DEV_WORKSTATION, loaded.activeTab)
        assertEquals(listOf(DEV_WORKSTATION, DEV_SELF), loaded.resolvedTabs.visibleTabs.map { it.deviceId })
        assertEquals("Studio Box", loaded.resolvedTabs.visibleTabs.first().effectiveLabel)
        assertEquals(2, loaded.resolvedTabs.visibleTabs.first().colorSlot)
        assertEquals(listOf(DEV_PERSONAL_TABLET), loaded.resolvedTabs.hiddenTabs.map { it.deviceId })

        // Reorder DEV_SELF up (index 1 -> index 0)
        controller.moveDeviceTab(DEV_SELF, -1)
        val saveCall = transport.calls.last { it.operation == "shelf.prefs.save" }
        val sentOrder = saveCall.args.getJSONArray("tab_order")
        assertEquals(DEV_SELF, sentOrder.getString(0))
        assertEquals(DEV_WORKSTATION, sentOrder.getString(1))

        // Fetch prefs directly via shelf.prefs.get
        val fetched = controller.getTabPreferences()
        assertNotNull(fetched)
        assertTrue(transport.calls.any { it.operation == "shelf.prefs.get" })

        // Update single device preference via shelf.prefs.set_device
        controller.updateDevicePref(
            ShelfDevicePrefPatch(
                deviceId = DEV_SELF,
                localAlias = ShelfPatchField.Value("Pocket"),
                colorSlot = ShelfPatchField.Value(5),
                isHidden = ShelfPatchField.Value(true)
            )
        )
        val setDevCall = transport.calls.last { it.operation == "shelf.prefs.set_device" }
        assertEquals(DEV_SELF, setDevCall.args.getString("device_id"))
        assertEquals("Pocket", setDevCall.args.getString("local_alias"))
        assertEquals(5, setDevCall.args.getInt("color_slot"))
        assertTrue(setDevCall.args.getBoolean("is_hidden"))

        // Reset all tab preferences -> reverts default_tab to "all" and unhides tabs
        controller.resetTabPreferences(deviceId = null)
        val resetCall = transport.calls.last { it.operation == "shelf.prefs.reset" }
        assertFalse(resetCall.args.has("device_id"))
        assertEquals(TAB_ALL, controller.uiState.value.activeTab)
        assertTrue(controller.uiState.value.resolvedTabs.hiddenTabs.isEmpty())
    }

    // -------------------------------------------------------------------------
    // 4. Search, Hit Counts, Cross-Device Escape Rail & Pagination
    // -------------------------------------------------------------------------

    @Test
    fun searchHitCountsCrossDeviceEscapeAndPaginationWork() = runBlocking {
        val transport = FakeTransport { op, args ->
            when (op) {
                "shelf.state" -> sampleStateJson(spacesEnabled = false)
                "teams.list" -> JSONObject().put("teams", JSONArray())
                "shelf.query" -> {
                    val tab = args.optString("tab", TAB_ALL)
                    val cursor = args.optString("cursor", "")
                    val query = args.optString("query", "")
                    when {
                        cursor == "page-2" -> sampleQueryJson(
                            tab = tab,
                            query = query,
                            items = listOf(sampleClipJson(CLIP_PAGE_2, DEV_SELF, "My Phone", previewText = "second page")),
                            hasMore = false,
                            nextCursor = null,
                            totalHits = 2,
                            tabHits = 2
                        )
                        tab == DEV_SELF && query == "release" -> sampleQueryJson(
                            tab = tab,
                            tabKind = "personal_device",
                            query = query,
                            items = emptyList(),
                            totalHits = 4,
                            tabHits = 0,
                            deviceHits = listOf(DEV_WORKSTATION to 4),
                            remoteHits = listOf(DEV_WORKSTATION to 4),
                            remoteHitTotal = 4
                        )
                        else -> sampleQueryJson(
                            tab = tab,
                            query = query,
                            items = listOf(sampleClipJson(CLIP_WORK_TEXT, DEV_WORKSTATION, "Desk Rig", previewText = "release v2")),
                            hasMore = true,
                            nextCursor = "page-2",
                            totalHits = 4,
                            tabHits = 1,
                            deviceHits = listOf(DEV_WORKSTATION to 4, DEV_SELF to 0)
                        )
                    }
                }
                "shelf.hits" -> JSONObject()
                    .put("query", args.optString("query"))
                    .put("effective_space", "both")
                    .put("total_hits", 5)
                    .put("pinned_hits", 1)
                    .put("team_hits", 0)
                    .put(
                        "hits",
                        JSONArray().put(
                            JSONObject()
                                .put("device_id", DEV_WORKSTATION)
                                .put("device_name", "Desk Rig")
                                .put("hit_count", 5)
                        )
                    )
                else -> JSONObject()
            }
        }

        val controller = QuickShelfController(transport = transport)
        controller.loadInitial()
        assertEquals(1, controller.uiState.value.visibleClips.size)
        assertTrue(controller.uiState.value.queryResult?.hasMore == true)

        // Load next page -> appends without losing page 1
        controller.loadMore()
        assertEquals(listOf(CLIP_WORK_TEXT, CLIP_PAGE_2), controller.uiState.value.visibleClips.map { it.id })
        assertFalse(controller.uiState.value.queryResult?.hasMore == true)

        // Switch to DEV_SELF and search "release" -> 0 local hits, 4 remote hits on DEV_WORKSTATION
        controller.selectTab(DEV_SELF)
        controller.updateQueryDraft("release")
        controller.submitQuery()

        val searched = controller.uiState.value
        assertEquals(ShelfQueryTabKind.PERSONAL_DEVICE, searched.queryResult?.tabKind)
        assertEquals(0, searched.visibleClips.size)
        assertEquals(4, searched.remoteHitTotal)
        assertEquals(1, searched.remoteHits.size)
        assertEquals(DEV_WORKSTATION, searched.remoteHits[0].deviceId)
        assertEquals(4, searched.hitCountsByDevice[DEV_WORKSTATION])

        // Switch to Pinned utility tab
        controller.selectTab(TAB_PINNED)
        assertEquals(TAB_PINNED, transport.calls.last { it.operation == "shelf.query" }.args.getString("tab"))
        controller.selectTab(DEV_SELF)

        // Explicit shelf.hits call excludes active personal device tab
        val hitsResp = controller.refreshHits()
        assertNotNull(hitsResp)
        assertEquals(5, hitsResp!!.totalHits)
        val hitsCall = transport.calls.last { it.operation == "shelf.hits" }
        assertEquals(DEV_SELF, hitsCall.args.getString("exclude_device_id"))
        assertEquals(5, controller.uiState.value.remoteHitTotal)

        // Filter toggles & reset
        controller.setTypeFilter(ShelfTypeFilter.LINK)
        controller.togglePinnedOnly()
        val filteredCall = transport.calls.last { it.operation == "shelf.query" }
        assertEquals("link", filteredCall.args.getString("type_filter"))
        assertTrue(filteredCall.args.getBoolean("pinned_only"))

        controller.resetFilters()
        assertEquals("", controller.uiState.value.query)
        assertEquals(ShelfTypeFilter.ALL, controller.uiState.value.typeFilter)
        assertFalse(controller.uiState.value.pinnedOnly)
    }

    // -------------------------------------------------------------------------
    // 5. Pins, Copy Modes, Action Dispatch & Team Inbox Actions
    // -------------------------------------------------------------------------

    @Test
    fun pinsCopyModesClipActionsAndTeamInboxDispatchCleanly() = runBlocking {
        val clipboardWrites = mutableListOf<ClipboardWrite>()
        val feedbackLog = mutableListOf<Pair<String, Boolean>>()
        var pinnedState = false

        val transport = FakeTransport { op, args ->
            when (op) {
                "shelf.state" -> sampleStateJson(spacesEnabled = true, activeScope = "both", workSafe = false)
                "teams.list" -> JSONObject().put("teams", JSONArray())
                "shelf.query" -> sampleQueryJson(
                    tab = args.optString("tab", TAB_ALL),
                    items = listOf(
                        sampleClipJson(CLIP_WORK_TEXT, DEV_WORKSTATION, "Desk Rig", isPinned = pinnedState, spaceId = "work"),
                        sampleClipJson(CLIP_PERSONAL_URL, DEV_SELF, "My Phone", primaryType = "Url", previewText = "https://example.test/?utm_source=demo", spaceId = "personal")
                    ),
                    teamItems = listOf(sampleTeamInboxItemJson(TEAM_ITEM_1, DEV_TEAM_A))
                )
                "shelf.clip.pin" -> {
                    pinnedState = args.optBoolean("pinned", !pinnedState)
                    JSONObject()
                        .put("pinned", pinnedState)
                        .put("changed_count", if (args.has("item_ids")) args.getJSONArray("item_ids").length() else 1)
                        .put("updated_ids", args.optJSONArray("item_ids") ?: JSONArray(listOf(args.optString("item_id"))))
                        .put("pinned_count", if (pinnedState) 1 else 0)
                }
                "shelf.clip.copy" -> {
                    val mode = args.optString("mode", "default")
                    val text = when (mode) {
                        "clean_url" -> "https://example.test/"
                        else -> if (args.has("team_item_id")) "team-secret-value" else "hydrated text"
                    }
                    JSONObject()
                        .put("copied", true)
                        .put("item_id", args.optString("item_id", args.optString("team_item_id")))
                        .put("mode", mode)
                        .put("text", text)
                        .put("html", if (mode == "default" && !args.has("team_item_id")) "<p>hydrated</p>" else JSONObject.NULL)
                        .put("sensitive", args.optBoolean("burn_otp", false))
                        .put("promoted", args.optBoolean("promote", true))
                        .put("burned", args.optBoolean("burn_otp", false))
                        .put("primary_type", "Text")
                }
                "shelf.clip.action" -> {
                    val action = args.getString("action")
                    JSONObject()
                        .put("ok", true)
                        .put("action", action)
                        .put("affected_count", 1)
                        .put("item_ids", args.optJSONArray("item_ids") ?: JSONArray(listOf(args.optString("item_id", TEAM_ITEM_1))))
                        .put("promoted_paste_id", if (action == "promote_team_item") CLIP_WORK_TEXT else JSONObject.NULL)
                        .put("expires_at_ms", if (action == "bridge_space") 1_700_000_900_000L else JSONObject.NULL)
                        .put("confirmed_count", if (action == "sync_to_peer") 1 else JSONObject.NULL)
                }
                else -> JSONObject()
            }
        }

        val controller = QuickShelfController(
            transport = transport,
            clipboardWriter = { text, html, sensitive ->
                clipboardWrites.add(ClipboardWrite(text, html, sensitive))
            },
            onFeedback = { msg, err -> feedbackLog.add(msg to err) }
        )
        controller.loadInitial()

        val workClip = controller.uiState.value.visibleClips.first { it.id == CLIP_WORK_TEXT }
        val urlClip = controller.uiState.value.visibleClips.first { it.id == CLIP_PERSONAL_URL }

        // Single pin toggle
        val pinResp = controller.togglePinClip(workClip)
        assertNotNull(pinResp)
        assertTrue(pinResp!!.pinned)

        // Batch pin
        controller.toggleSelectClip(CLIP_WORK_TEXT)
        controller.toggleSelectClip(CLIP_PERSONAL_URL)
        assertEquals(2, controller.uiState.value.selectedClipIds.size)
        controller.batchPinClips(listOf(CLIP_WORK_TEXT, CLIP_PERSONAL_URL), pinned = false)
        assertTrue(controller.uiState.value.selectedClipIds.isEmpty())

        // Copy clean URL via shelf.clip.copy
        val cleanCopy = controller.copyClip(urlClip, mode = ShelfCopyMode.CLEAN_URL)
        assertNotNull(cleanCopy)
        assertEquals("https://example.test/", clipboardWrites.last().text)
        assertNull(clipboardWrites.last().html)
        assertFalse(clipboardWrites.last().sensitive)

        // Copy OTP with burn_otp=true marks sensitive
        val otpCopy = controller.copyClip(workClip, mode = ShelfCopyMode.DEFAULT, burnOtp = true)
        assertTrue(otpCopy!!.burned)
        assertTrue(clipboardWrites.last().sensitive)

        // Delete & Undo restore
        controller.deleteClips(listOf(CLIP_WORK_TEXT))
        assertEquals(listOf(CLIP_WORK_TEXT), controller.uiState.value.lastDeletedClipIds)
        controller.restoreDeletedClips()
        assertTrue(controller.uiState.value.lastDeletedClipIds.isEmpty())
        assertEquals("restore", transport.calls.last { it.operation == "shelf.clip.action" }.args.getString("action"))

        // Space move, bridge, sync_to_peer, keep_offline, edit_text, set_tags
        controller.moveClipSpace(listOf(CLIP_PERSONAL_URL), ShelfSpaceId.WORK)
        controller.bridgeClipOnce(CLIP_WORK_TEXT, ShelfSpaceId.PERSONAL, ttlSecs = 900L)
        controller.syncClipsToPeer(listOf(CLIP_WORK_TEXT), DEV_WORKSTATION, "Desk Rig")
        controller.keepClipOffline(CLIP_WORK_TEXT)
        controller.editClipText(CLIP_WORK_TEXT, "updated synthetic body")
        controller.setClipTags(CLIP_WORK_TEXT, listOf("release", "  notes ", "release"))

        val actionOps = transport.calls.filter { it.operation == "shelf.clip.action" }.map { it.args.getString("action") }
        assertTrue(actionOps.containsAll(listOf("delete", "restore", "move_space", "bridge_space", "sync_to_peer", "keep_offline", "edit_text", "set_tags")))
        val tagsCall = transport.calls.last { it.operation == "shelf.clip.action" && it.args.getString("action") == "set_tags" }
        assertEquals(2, tagsCall.args.getJSONArray("tags").length())

        // Team Inbox isolated copy, reveal toggle, promote, dismiss
        controller.selectTab(TAB_TEAM)
        val teamItem = controller.uiState.value.visibleTeamItems.single()
        controller.toggleRevealTeamItem(teamItem.teamItemId)
        assertTrue(teamItem.teamItemId in controller.uiState.value.revealedTeamItemIds)

        controller.copyTeamItem(teamItem)
        assertEquals("team-secret-value", clipboardWrites.last().text)
        assertTrue("Sensitive team item must mark OS clipboard sensitive", clipboardWrites.last().sensitive)

        controller.promoteTeamItem(teamItem)
        controller.dismissTeamItem(teamItem)
        val teamActions = transport.calls.filter { it.operation == "shelf.clip.action" }.map { it.args.getString("action") }
        assertTrue("promote_team_item" in teamActions)
        assertTrue("dismiss_team_item" in teamActions)
    }

    // -------------------------------------------------------------------------
    // 6. Spaces Work Safe Lock & Guards
    // -------------------------------------------------------------------------

    @Test
    fun spacesWorkSafeLocksPersonalClipsMutationsAndTeamPromotion() = runBlocking {
        var workSafe = false
        var activeScope = "work"
        val futureBridgeExpiryMs = System.currentTimeMillis() + 600_000L
        val expiredBridgeMs = 1_700_000_000_000L
        val feedback = mutableListOf<Pair<String, Boolean>>()
        val clipboardWrites = mutableListOf<ClipboardWrite>()

        val transport = FakeTransport { op, args ->
            when (op) {
                "shelf.state" -> sampleStateJson(spacesEnabled = true, activeScope = activeScope, workSafe = workSafe)
                "teams.list" -> JSONObject().put("teams", JSONArray())
                "shelf.query" -> sampleQueryJson(
                    tab = args.optString("tab", TAB_ALL),
                    spacesEnabled = true,
                    effectiveSpace = if (workSafe) "work" else activeScope,
                    workSafe = workSafe,
                    items = listOf(
                        sampleClipJson(CLIP_WORK_TEXT, DEV_WORKSTATION, "Desk Rig", spaceId = "work"),
                        // Active unexpired bridged Personal->Work clip: visible & copyable in WORK when !workSafe,
                        // but STRICTLY HIDDEN & COPY-BLOCKED when workSafe == true!
                        sampleClipJson(
                            CLIP_BRIDGED_ACTIVE,
                            DEV_SELF,
                            "My Phone",
                            previewText = "bridged snippet",
                            spaceId = "personal",
                            isBridged = true,
                            bridgedExpiresAtMs = futureBridgeExpiryMs
                        ),
                        // Expired bridged Personal clip: hidden & copy-blocked in WORK and under Work Safe!
                        sampleClipJson(
                            CLIP_BRIDGED_EXPIRED,
                            DEV_SELF,
                            "My Phone",
                            previewText = "expired bridged snippet",
                            spaceId = "personal",
                            isBridged = true,
                            bridgedExpiresAtMs = expiredBridgeMs
                        ),
                        // Defense-in-depth: unbridged Personal clip is hidden in WORK and under work_safe!
                        sampleClipJson(CLIP_PERSONAL_URL, DEV_SELF, "My Phone", spaceId = "personal")
                    ),
                    teamItems = listOf(sampleTeamInboxItemJson(TEAM_ITEM_1, DEV_TEAM_A))
                )
                "shelf.clip.copy" -> JSONObject()
                    .put("copied", true)
                    .put("item_id", args.optString("item_id"))
                    .put("mode", args.optString("mode", "default"))
                    .put("text", "bridged snippet")
                    .put("html", JSONObject.NULL)
                    .put("sensitive", false)
                    .put("promoted", false)
                    .put("burned", false)
                    .put("primary_type", "Text")
                "shelf.spaces.get" -> sampleSpacesJson(enabled = true, activeScope = activeScope, workSafe = workSafe)
                "shelf.spaces.set" -> {
                    if (args.has("work_safe")) workSafe = args.getBoolean("work_safe")
                    if (args.has("active_scope")) activeScope = args.getString("active_scope")
                    if (workSafe) activeScope = "work"
                    sampleSpacesJson(enabled = true, activeScope = activeScope, workSafe = workSafe)
                }
                "shelf.clip.action" -> JSONObject()
                    .put("ok", true)
                    .put("action", args.getString("action"))
                    .put("affected_count", 1)
                    .put("item_ids", JSONArray(listOf(TEAM_ITEM_1)))
                else -> JSONObject()
            }
        }

        val controller = QuickShelfController(
            transport = transport,
            clipboardWriter = { text, html, sensitive ->
                clipboardWrites.add(ClipboardWrite(text, html, sensitive))
            },
            onFeedback = { msg, err -> feedback.add(msg to err) }
        )

        // Phase 1: effectiveSpace == WORK && !workSafe -> Work + active unexpired Personal->Work bridge visible & copyable
        controller.loadInitial()
        val initialQueryCall = transport.calls.last { it.operation == "shelf.query" }
        assertEquals("work", initialQueryCall.args.getString("space_scope"))
        assertEquals(
            listOf(CLIP_WORK_TEXT, CLIP_BRIDGED_ACTIVE),
            controller.uiState.value.visibleClips.map { it.id }
        )

        val activeBridgedClip = controller.uiState.value.visibleClips.first { it.id == CLIP_BRIDGED_ACTIVE }
        assertTrue(activeBridgedClip.isActivelyBridged())
        assertFalse("Personal bridge must NOT be marked visible in Work Safe", activeBridgedClip.isVisibleInWorkSafe())
        assertFalse(controller.isBlockedByWorkSafe(activeBridgedClip))
        val bridgedCopyInWork = controller.copyClip(activeBridgedClip)
        assertNotNull("Active Personal->Work bridge remains copyable when !workSafe", bridgedCopyInWork)
        assertEquals("bridged snippet", clipboardWrites.last().text)

        // Expired bridge is hidden & copy-blocked even when !workSafe in WORK scope
        val expiredBridgedClip = QuickShelfCodec.parseShelfClip(
            sampleClipJson(
                CLIP_BRIDGED_EXPIRED,
                DEV_SELF,
                "My Phone",
                spaceId = "personal",
                isBridged = true,
                bridgedExpiresAtMs = expiredBridgeMs
            )
        )
        assertFalse(expiredBridgedClip.isActivelyBridged())
        assertFalse(expiredBridgedClip.isVisibleInWorkSafe())
        assertNull(controller.copyClip(expiredBridgedClip))

        // Verify query scope clamping never broadens beyond active space
        val workSpacesInfo = controller.uiState.value.spaces
        assertEquals(
            ShelfSpaceScope.WORK,
            QuickShelfCodec.resolveEffectiveSpaceScope(workSpacesInfo, requested = ShelfSpaceScope.BOTH)
        )

        // Phase 1b: Select bridged Personal clip while !workSafe -> refreshSpaces() flips workSafe=true ->
        // selection is cleared and stale batch/move/delete/beam calls with that id send ZERO transport calls!
        controller.toggleSelectClip(CLIP_BRIDGED_ACTIVE)
        assertEquals(listOf(CLIP_BRIDGED_ACTIVE), controller.uiState.value.selectedClipIds)
        workSafe = true
        val refreshedLocked = controller.refreshSpaces()
        assertNotNull(refreshedLocked)
        assertTrue(refreshedLocked!!.workSafe)
        assertTrue(
            "refreshSpaces turning Work Safe ON must clear selectedClipIds",
            controller.uiState.value.selectedClipIds.isEmpty()
        )
        assertEquals(listOf(CLIP_WORK_TEXT), controller.uiState.value.visibleClips.map { it.id })
        val callsBeforeStaleBatch = transport.calls.size
        assertNull(controller.batchPinClips(listOf(CLIP_BRIDGED_ACTIVE), pinned = true))
        assertNull(controller.moveClipSpace(listOf(CLIP_BRIDGED_ACTIVE), ShelfSpaceId.WORK))
        assertNull(controller.deleteClips(listOf(CLIP_BRIDGED_ACTIVE)))
        assertNull(controller.syncClipsToPeer(listOf(CLIP_BRIDGED_ACTIVE), DEV_WORKSTATION, "Desk Rig"))
        assertEquals(
            "Stale bridged Personal clip ID must trigger zero transport calls under Work Safe",
            callsBeforeStaleBatch,
            transport.calls.size
        )
        controller.toggleSelectClip(CLIP_BRIDGED_ACTIVE)
        assertTrue(controller.uiState.value.selectedClipIds.isEmpty())

        // Phase 2: Explicit setSpaces(workSafe = true) -> strictly excludes ALL Personal clips INCLUDING active unexpired Personal->Work bridges!
        val locked = controller.setSpaces(workSafe = true)
        assertNotNull(locked)
        assertTrue(locked!!.workSafe)
        assertEquals(ShelfSpaceScope.WORK, controller.uiState.value.effectiveSpaceScope)
        assertEquals("work", transport.calls.last { it.operation == "shelf.query" }.args.getString("space_scope"))
        assertEquals(
            "Work Safe must strictly exclude active unexpired Personal bridges",
            listOf(CLIP_WORK_TEXT),
            controller.uiState.value.visibleClips.map { it.id }
        )

        // Active unexpired Personal->Work bridge is STRICTLY COPY-BLOCKED & PIN-BLOCKED under Work Safe!
        val copyCountBeforeWorkSafeBlock = transport.calls.count { it.operation == "shelf.clip.copy" }
        assertTrue(controller.isBlockedByWorkSafe(activeBridgedClip))
        assertNull(controller.copyClip(activeBridgedClip))
        assertNull(controller.togglePinClip(activeBridgedClip))
        assertEquals(copyCountBeforeWorkSafeBlock, transport.calls.count { it.operation == "shelf.clip.copy" })

        // Expired bridged & unbridged Personal clips are also copy-blocked under Work Safe
        assertNull(controller.copyClip(expiredBridgedClip))
        val personalClip = QuickShelfCodec.parseShelfClip(sampleClipJson(CLIP_PERSONAL_URL, DEV_SELF, "My Phone", spaceId = "personal"))
        assertNull(controller.copyClip(personalClip))

        // Attempting to cycle space or switch to Personal while work_safe=true is rejected without hitting backend
        val spacesSetCallsBeforeLockGuards = transport.calls.count { it.operation == "shelf.spaces.set" }
        assertNull(controller.cycleSpaceScope())
        assertNull(controller.setSpaces(activeScope = ShelfSpaceScope.PERSONAL))
        assertTrue(feedback.any { it.second && it.first.contains("Work Safe") })
        assertEquals(spacesSetCallsBeforeLockGuards, transport.calls.count { it.operation == "shelf.spaces.set" })

        // Attempting to move/bridge to Personal while work_safe=true is blocked
        assertNull(controller.moveClipSpace(listOf(CLIP_WORK_TEXT), ShelfSpaceId.PERSONAL))
        assertNull(controller.bridgeClipOnce(CLIP_WORK_TEXT, ShelfSpaceId.PERSONAL))

        // Promoting a team item under work_safe MUST pass space_id="work" (never "personal")
        controller.selectTab(TAB_TEAM)
        val teamItem = controller.uiState.value.visibleTeamItems.single()
        controller.promoteTeamItem(teamItem)
        val promoteCall = transport.calls.last { it.operation == "shelf.clip.action" }
        assertEquals("promote_team_item", promoteCall.args.getString("action"))
        assertEquals("work", promoteCall.args.getString("space_id"))

        // Phase 3: Atomic unlock + switch to personal + device role update in one call (contract addendum #10)
        val unlocked = controller.setSpaces(
            workSafe = false,
            activeScope = ShelfSpaceScope.PERSONAL,
            deviceId = DEV_WORKSTATION,
            deviceRole = ShelfDeviceSpaceRole.DUAL
        )
        assertNotNull(unlocked)
        assertFalse(unlocked!!.workSafe)
        assertEquals(ShelfSpaceScope.PERSONAL, unlocked.effectiveScope)
        assertEquals(
            ShelfSpaceScope.PERSONAL,
            QuickShelfCodec.resolveEffectiveSpaceScope(unlocked, requested = ShelfSpaceScope.BOTH)
        )
        assertEquals("personal", transport.calls.last { it.operation == "shelf.query" }.args.getString("space_scope"))
        val setSpacesCall = transport.calls.last { it.operation == "shelf.spaces.set" }
        assertEquals(DEV_WORKSTATION, setSpacesCall.args.getString("device_id"))
        assertEquals("dual", setSpacesCall.args.getString("device_role"))

        // refreshSpaces calls shelf.spaces.get
        val refreshed = controller.refreshSpaces()
        assertNotNull(refreshed)
        assertTrue(transport.calls.any { it.operation == "shelf.spaces.get" })
    }

    // -------------------------------------------------------------------------
    // 7. External `stateVersion` Bumps (Spaces, `backup.restore`, Inbox)
    // -------------------------------------------------------------------------

    @Test
    fun externalStateVersionBumpsRefreshSpacesBackupRestoreAndInboxSafely() = runBlocking {
        var activeScope = "both"
        var workSafe = false
        var unreadInboxCount = 1
        var backendItems = listOf(
            sampleClipJson(CLIP_WORK_TEXT, DEV_WORKSTATION, "Desk Rig", previewText = "work clip", spaceId = "work"),
            sampleClipJson(CLIP_PERSONAL_URL, DEV_SELF, "My Phone", previewText = "personal clip", spaceId = "personal")
        )
        var backendTeamItems = listOf(sampleTeamInboxItemJson(TEAM_ITEM_1, DEV_TEAM_A))
        var backendTeamDevices = listOf(sampleTeamDeviceTabJson(DEV_TEAM_A, "Alex Laptop", online = true, inboxItemCount = 1))

        var gateNextStateCall = false
        var stateStarted: CompletableDeferred<Unit>? = null
        var releaseState: CompletableDeferred<Unit>? = null

        val teamsPayload = JSONObject().put(
            "teams",
            JSONArray().put(
                JSONObject()
                    .put("id", TEAM_ID)
                    .put("name", "Core Platform")
                    .put(
                        "members",
                        JSONArray().put(
                            JSONObject()
                                .put("id", MEMBER_ID)
                                .put("name", "Alex Rivera")
                                .put(
                                    "devices",
                                    JSONArray().put(
                                        JSONObject().put("id", DEV_TEAM_A).put("name", "Alex Laptop").put("online", true)
                                    )
                                )
                        )
                    )
            )
        )

        val transport = FakeTransport { op, args ->
            when (op) {
                "shelf.state" -> {
                    val snapshotUnread = unreadInboxCount
                    if (gateNextStateCall) {
                        gateNextStateCall = false
                        stateStarted?.complete(Unit)
                        releaseState?.await()
                    }
                    sampleStateJson(
                        spacesEnabled = true,
                        activeScope = activeScope,
                        workSafe = workSafe,
                        teamDevices = if (activeScope == "personal" && !workSafe) emptyList() else backendTeamDevices,
                        unreadTeamInboxCount = snapshotUnread
                    )
                }
                "teams.list" -> teamsPayload
                "shelf.query" -> sampleQueryJson(
                    tab = args.optString("tab", TAB_ALL),
                    tabKind = when (args.optString("tab", TAB_ALL)) {
                        TAB_ALL -> "all"
                        TAB_PINNED -> "pinned"
                        TAB_TEAM -> "team"
                        DEV_TEAM_A -> "team_device"
                        else -> "personal_device"
                    },
                    spacesEnabled = true,
                    effectiveSpace = if (workSafe) "work" else activeScope,
                    workSafe = workSafe,
                    items = backendItems,
                    teamItems = backendTeamItems
                )
                else -> JSONObject()
            }
        }

        val stateVersionFlow = MutableStateFlow(10L)
        val controller = QuickShelfController(transport = transport)
        controller.loadInitial(applyDefaultTab = true, initialStateVersion = stateVersionFlow.value)

        val observerJob = launch { controller.observeStateVersion(stateVersionFlow) }
        yield()

        // Initial collected value (10L) MUST be ignored so initial load is never duplicated
        assertEquals(1, transport.calls.count { it.operation == "shelf.state" })
        assertEquals(1, transport.calls.count { it.operation == "teams.list" })
        assertEquals(1, transport.calls.count { it.operation == "shelf.query" })
        assertFalse(
            "shelf.state must not send a stale space_scope override",
            transport.calls.last { it.operation == "shelf.state" }.args.has("space_scope")
        )
        assertEquals("both", transport.calls.last { it.operation == "shelf.query" }.args.getString("space_scope"))

        // Duplicate / stale stateVersion calls are ignored without touching transport
        assertFalse(controller.onExternalStateVersionChanged(10L))
        assertFalse(controller.onExternalStateVersionChanged(9L))
        assertEquals(1, transport.calls.count { it.operation == "shelf.state" })

        // User selects team_device tab DEV_TEAM_A while in BOTH scope
        controller.selectTab(DEV_TEAM_A)
        assertEquals(DEV_TEAM_A, controller.uiState.value.activeTab)
        assertTrue(controller.uiState.value.isTeamView)

        // 1. External Spaces change switches activeScope -> "personal" and bumps stateVersion -> 11L
        activeScope = "personal"
        stateVersionFlow.value = 11L
        repeat(10) {
            if (transport.calls.count { it.operation == "shelf.state" } < 2) yield()
        }
        yield()

        assertEquals(2, transport.calls.count { it.operation == "shelf.state" })
        assertEquals(2, transport.calls.count { it.operation == "teams.list" })
        assertEquals(
            "Hidden team_device tab must fall back cleanly to 'all' before querying",
            TAB_ALL,
            controller.uiState.value.activeTab
        )
        assertFalse(controller.uiState.value.isTeamView)
        val afterSpacesQuery = transport.calls.last { it.operation == "shelf.query" }
        assertEquals(TAB_ALL, afterSpacesQuery.args.getString("tab"))
        assertEquals("personal", afterSpacesQuery.args.getString("space_scope"))
        assertEquals(listOf(CLIP_PERSONAL_URL), controller.uiState.value.visibleClips.map { it.id })

        // Re-emitting duplicate version 11L does not trigger extra refresh or loop
        stateVersionFlow.value = 11L
        yield()
        assertEquals(2, transport.calls.count { it.operation == "shelf.state" })

        // 2. External backup.restore restores Work clip + enables Work Safe + updates unread inbox count, bumps -> 12L
        activeScope = "work"
        workSafe = true
        unreadInboxCount = 2
        backendItems = listOf(
            sampleClipJson(CLIP_RESTORED_WORK, DEV_WORKSTATION, "Desk Rig", previewText = "restored work clip", spaceId = "work"),
            sampleClipJson(
                CLIP_BRIDGED_ACTIVE,
                DEV_SELF,
                "My Phone",
                previewText = "restored personal bridge",
                spaceId = "personal",
                isBridged = true,
                bridgedExpiresAtMs = System.currentTimeMillis() + 600_000L
            )
        )
        stateVersionFlow.value = 12L
        repeat(10) {
            if (transport.calls.count { it.operation == "shelf.state" } < 3) yield()
        }
        yield()

        assertEquals(3, transport.calls.count { it.operation == "shelf.state" })
        assertEquals(3, transport.calls.count { it.operation == "teams.list" })
        assertTrue(controller.uiState.value.spaces.workSafe)
        assertEquals(2, controller.uiState.value.state?.unreadTeamInboxCount)
        assertEquals("work", transport.calls.last { it.operation == "shelf.query" }.args.getString("space_scope"))
        assertEquals(
            "Restored Work clip visible; restored Personal bridge strictly excluded under Work Safe",
            listOf(CLIP_RESTORED_WORK),
            controller.uiState.value.visibleClips.map { it.id }
        )

        // 3. External inbox mutation adds TEAM_ITEM_2 and increments unreadTeamInboxCount -> 3, bumps -> 13L
        controller.selectTab(TAB_TEAM)
        unreadInboxCount = 3
        backendTeamItems = listOf(
            sampleTeamInboxItemJson(TEAM_ITEM_1, DEV_TEAM_A),
            sampleTeamInboxItemJson(TEAM_ITEM_2, DEV_TEAM_A)
        )
        stateVersionFlow.value = 13L
        repeat(10) {
            if (transport.calls.count { it.operation == "shelf.state" } < 4) yield()
        }
        yield()

        assertEquals(4, transport.calls.count { it.operation == "shelf.state" })
        assertEquals(3, controller.uiState.value.state?.unreadTeamInboxCount)
        assertEquals(listOf(TEAM_ITEM_1, TEAM_ITEM_2), controller.uiState.value.visibleTeamItems.map { it.teamItemId })

        // 4. Rapid consecutive bumps (14 -> 15 -> 16 -> 17) coalesce cleanly and settle on latest state without looping
        val stateCallsBeforeBurst = transport.calls.count { it.operation == "shelf.state" }
        stateStarted = CompletableDeferred()
        releaseState = CompletableDeferred()
        gateNextStateCall = true
        unreadInboxCount = 4
        stateVersionFlow.value = 14L
        stateStarted!!.await()

        stateVersionFlow.value = 15L
        stateVersionFlow.value = 16L
        unreadInboxCount = 5
        stateVersionFlow.value = 17L
        releaseState!!.complete(Unit)

        repeat(20) {
            if (controller.uiState.value.state?.unreadTeamInboxCount != 5) yield()
        }
        yield()

        assertEquals(5, controller.uiState.value.state?.unreadTeamInboxCount)
        val burstStateCalls = transport.calls.count { it.operation == "shelf.state" } - stateCallsBeforeBurst
        assertEquals(
            "Rapid 14->15->16->17 bumps must coalesce onto latest state (in-flight 14 + settled 17)",
            2,
            burstStateCalls
        )
        assertFalse(controller.onExternalStateVersionChanged(17L))

        observerJob.cancel()
    }

    // -------------------------------------------------------------------------
    // 8. Error Recovery & Graceful `teams.list` Failure
    // -------------------------------------------------------------------------

    @Test
    fun errorRecoveryAndGracefulTeamsListFailureHoldCleanState() = runBlocking {
        var failState = true
        val transport = FakeTransport { op, args ->
            when (op) {
                "shelf.state" -> {
                    if (failState) throw IllegalStateException("Engine offline")
                    sampleStateJson(spacesEnabled = false)
                }
                "teams.list" -> throw IllegalStateException("Teams not initialized")
                "shelf.query" -> sampleQueryJson(
                    tab = args.optString("tab", TAB_ALL),
                    items = listOf(sampleClipJson(CLIP_WORK_TEXT, DEV_SELF, "My Phone"))
                )
                else -> JSONObject()
            }
        }

        val controller = QuickShelfController(transport = transport)
        controller.loadInitial()

        // Initial error sets clean recovery state
        assertFalse(controller.uiState.value.isInitialLoading)
        assertNull(controller.uiState.value.state)
        assertEquals("Engine offline", controller.uiState.value.errorMessage)

        // Retry succeeds even though teams.list still throws
        failState = false
        controller.loadInitial()
        assertNull(controller.uiState.value.errorMessage)
        assertNotNull(controller.uiState.value.state)
        assertTrue(controller.uiState.value.teams.isEmpty())
        assertEquals(1, controller.uiState.value.visibleClips.size)
    }

    // -------------------------------------------------------------------------
    // Synthetic Fixture Builders (100% Synthetic)
    // -------------------------------------------------------------------------

    private fun sampleSpacesJson(
        enabled: Boolean,
        activeScope: String = "both",
        workSafe: Boolean = false
    ): JSONObject {
        val effective = if (enabled && workSafe) "work" else activeScope
        return JSONObject()
            .put("enabled", enabled)
            .put("active_scope", activeScope)
            .put("effective_scope", effective)
            .put("work_safe", workSafe)
            .put("personal_locked", enabled && workSafe)
            .put("auto_detect_app_space", true)
            .put("require_biometric_personal_unlock", false)
            .put(
                "device_roles",
                JSONObject()
                    .put(DEV_SELF, "dual")
                    .put(DEV_WORKSTATION, "work")
                    .put(DEV_PERSONAL_TABLET, "personal")
            )
            .put("routing_rules", JSONArray())
    }

    private fun sampleDeviceTabJson(
        deviceId: String,
        name: String,
        platform: String,
        isSelf: Boolean,
        online: Boolean,
        spaceRole: String,
        totalClips: Int = 5,
        score: Double = 1.0,
        isRevoked: Boolean = false
    ): JSONObject = JSONObject()
        .put("device_id", deviceId)
        .put("display_name", name)
        .put("raw_device_name", name)
        .put("local_alias", JSONObject.NULL)
        .put("platform", platform)
        .put("is_self", isSelf)
        .put("online", online)
        .put("is_revoked", isRevoked)
        .put("is_pinned_tab", false)
        .put("pin_order", JSONObject.NULL)
        .put("is_hidden", false)
        .put("order_index", JSONObject.NULL)
        .put("color_slot", defaultShelfColorSlot(deviceId))
        .put("space_role", spaceRole)
        .put("total_clips", totalClips)
        .put("clips_24h", totalClips)
        .put("has_active_otp", false)
        .put("last_clip_ms", 1_700_000_000_000L)
        .put("last_seen_ms", 1_700_000_000_000L)
        .put("latency_ms", if (online) 4.2 else JSONObject.NULL)
        .put("score", score)
        .put("tab_kind", "personal")

    private fun sampleTeamDeviceTabJson(
        deviceId: String,
        name: String,
        online: Boolean,
        inboxItemCount: Int = 1
    ): JSONObject = JSONObject()
        .put("device_id", deviceId)
        .put("display_name", name)
        .put("raw_device_name", name)
        .put("local_alias", JSONObject.NULL)
        .put("platform", "macOS")
        .put("is_self", false)
        .put("online", online)
        .put("is_pinned_tab", false)
        .put("pin_order", JSONObject.NULL)
        .put("is_hidden", false)
        .put("order_index", JSONObject.NULL)
        .put("color_slot", 1)
        .put("space_role", "work")
        .put("latency_ms", if (online) 6.5 else JSONObject.NULL)
        .put("team_id", TEAM_ID)
        .put("team_name", "Core Platform")
        .put("team_monogram", "CP")
        .put("member_id", MEMBER_ID)
        .put("member_name", "Alex Rivera")
        .put("inbox_item_count", inboxItemCount)
        .put("tab_kind", "team")

    private fun sampleStateJson(
        spacesEnabled: Boolean,
        activeScope: String = "both",
        workSafe: Boolean = false,
        teamDevices: List<JSONObject> = emptyList(),
        unreadTeamInboxCount: Int = 1,
        prefs: JSONObject = JSONObject()
            .put("default_tab", TAB_ALL)
            .put("tab_order", JSONArray())
            .put("hidden_device_ids", JSONArray())
            .put("device_prefs", JSONArray())
    ): JSONObject {
        val spaces = sampleSpacesJson(spacesEnabled, activeScope, workSafe)
        val devices = JSONArray()
            .put(sampleDeviceTabJson(DEV_SELF, "My Phone", "Android", isSelf = true, online = true, spaceRole = "dual", score = 10.0))
            .put(sampleDeviceTabJson(DEV_WORKSTATION, "Desk Rig", "Linux", isSelf = false, online = true, spaceRole = "work", score = 6.0))
            .put(sampleDeviceTabJson(DEV_PERSONAL_TABLET, "Home Tablet", "iOS", isSelf = false, online = false, spaceRole = "personal", score = 2.0))
        val archived = JSONArray()
            .put(sampleDeviceTabJson(DEV_ARCHIVED, "Old Laptop", "Windows", isSelf = false, online = false, spaceRole = "dual", totalClips = 12, isRevoked = true))
        val teamDevsArr = JSONArray().apply { teamDevices.forEach { put(it) } }
        return JSONObject()
            .put("local_device_id", DEV_SELF)
            .put("devices", devices)
            .put("zero_clip_devices", JSONArray())
            .put("archived_devices", archived)
            .put("team_devices", teamDevsArr)
            .put("active_team_circles_count", 1)
            .put("unread_team_inbox_count", unreadTeamInboxCount)
            .put("pinned_count", 1)
            .put("total_personal_clips", 15)
            .put("spaces", spaces)
            .put("spaces_enabled", spacesEnabled)
            .put("active_space", activeScope)
            .put("effective_space", spaces.getString("effective_scope"))
            .put("work_safe", workSafe)
            .put("prefs", prefs)
    }

    private fun sampleClipJson(
        id: String,
        originDeviceId: String,
        originDeviceName: String,
        primaryType: String = "Text",
        previewText: String = "Synthetic clip content",
        isPinned: Boolean = false,
        spaceId: String = "personal",
        isBridged: Boolean = false,
        bridgedExpiresAtMs: Long? = null,
        includeOtp: Boolean = false,
        includeColor: Boolean = false,
        thumbnailB64: String? = null
    ): JSONObject = JSONObject().apply {
        put("id", id)
        put("origin_device_id", originDeviceId)
        put("origin_device_name", originDeviceName)
        put("created_ms", 1_700_000_000_000L)
        put("updated_ms", 1_700_000_050_000L)
        put("updated_device_id", originDeviceId)
        put("primary_type", primaryType)
        put("preview_text", previewText)
        put("clipboard_html", JSONObject.NULL)
        put("source_app_id", "org.example.app")
        put("source_app_name", "Editor")
        put("is_code_snippet", false)
        put("code_language", JSONObject.NULL)
        if (includeColor) {
            put(
                "color_info",
                JSONObject().put("r", 142).put("g", 160).put("b", 255).put("a", 255).put("hex", "#8EA0FF")
            )
        }
        put("is_pinned", isPinned)
        put("kept_offline", false)
        put("gated_peer_ids", JSONArray())
        put("acked_peer_ids", JSONArray(listOf(DEV_WORKSTATION)))
        put("tags", JSONArray(listOf("synthetic")))
        put("ocr_text", JSONObject.NULL)
        put("url_title", JSONObject.NULL)
        put("total_size_bytes", previewText.length.toLong())
        put("file_name", JSONObject.NULL)
        put(
            "file_entries",
            JSONArray().put(
                JSONObject().put("relative_path", "docs/spec.txt").put("size_bytes", 128L).put("is_dir", false)
            )
        )
        put("image_width", if (primaryType == "Image") 640 else JSONObject.NULL)
        put("image_height", if (primaryType == "Image") 480 else JSONObject.NULL)
        put("thumbnail_b64", thumbnailB64 ?: JSONObject.NULL)
        put("mime_type", if (primaryType == "Image") "image/png" else JSONObject.NULL)
        put("blob_cached", true)
        put("blob_cached_locally", true)
        put("expires_at_ms", if (includeOtp) 1_700_000_300_000L else JSONObject.NULL)
        if (includeOtp) {
            put(
                "otp_info",
                JSONObject()
                    .put("code", "654321")
                    .put("normalized_code", "654321")
                    .put("service_name", "Example Auth")
                    .put("domain_hint", "auth.example.test")
                    .put("channel", "sms")
                    .put("sender_label", "Example")
                    .put("confidence", 99)
                    .put("consumed_at_ms", JSONObject.NULL)
            )
            put("smart_lens", "codes")
            put(
                "detected_entities",
                JSONArray().put(
                    JSONObject()
                        .put("kind", "otp")
                        .put("value", "654321")
                        .put("label", "Example code")
                        .put("action_url", JSONObject.NULL)
                        .put("metadata", JSONObject.NULL)
                )
            )
        } else {
            put("smart_lens", "notes")
            put("detected_entities", JSONArray())
        }
        put("space_id", spaceId)
        put("is_bridged", isBridged)
        put("bridged_expires_at_ms", bridgedExpiresAtMs ?: JSONObject.NULL)
    }

    private fun sampleTeamInboxItemJson(teamItemId: String, senderDeviceId: String): JSONObject = JSONObject()
        .put("team_item_id", teamItemId)
        .put("dispatch_id", DISPATCH_1)
        .put("team_circle_id", TEAM_ID)
        .put("team_circle_name", "Engineering")
        .put("team_circle_monogram", "EN")
        .put("sender_user_id", MEMBER_ID)
        .put("sender_display_name", "Alex Rivera")
        .put("sender_initials", "AR")
        .put("sender_device_id", senderDeviceId)
        .put("sender_device_name", "Alex Laptop")
        .put("received_at_ms", 1_700_000_010_000L)
        .put("expires_at_ms", 1_700_014_410_000L)
        .put("primary_type", "Text")
        .put("preview_text", "Synthetic shared deployment checklist")
        .put("is_code_snippet", false)
        .put("code_language", JSONObject.NULL)
        .put("color_info", JSONObject.NULL)
        .put("file_name", JSONObject.NULL)
        .put("thumbnail_b64", JSONObject.NULL)
        .put("mime_type", JSONObject.NULL)
        .put("total_size_bytes", 37L)
        .put("ocr_text", JSONObject.NULL)
        .put("marked_sensitive", true)
        .put("blake3_receipt", "0123456789abcdef")
        .put("promoted_paste_id", JSONObject.NULL)
        .put("is_dismissed", false)
        .put("is_read", false)
        .put("note", "Synthetic note")

    private fun sampleQueryJson(
        tab: String,
        tabKind: String = "all",
        query: String = "",
        typeFilter: String = "all",
        effectiveSpace: String = "both",
        spacesEnabled: Boolean = false,
        workSafe: Boolean = false,
        items: List<JSONObject> = emptyList(),
        teamItems: List<JSONObject> = emptyList(),
        hasMore: Boolean = false,
        nextCursor: String? = null,
        totalHits: Int = items.size,
        tabHits: Int = items.size,
        pinnedHits: Int = items.count { it.optBoolean("is_pinned") },
        teamHits: Int = teamItems.size,
        deviceHits: List<Pair<String, Int>> = emptyList(),
        remoteHits: List<Pair<String, Int>> = emptyList(),
        remoteHitTotal: Int = remoteHits.sumOf { it.second }
    ): JSONObject = JSONObject()
        .put("tab", tab)
        .put("tab_kind", tabKind)
        .put("query", query)
        .put("type_filter", typeFilter)
        .put("effective_space", effectiveSpace)
        .put("spaces_enabled", spacesEnabled)
        .put("work_safe", workSafe)
        .put("items", JSONArray().apply { items.forEach { put(it) } })
        .put("active_otps", JSONArray())
        .put("team_items", JSONArray().apply { teamItems.forEach { put(it) } })
        .put("next_cursor", nextCursor ?: JSONObject.NULL)
        .put("has_more", hasMore)
        .put("total_hits", totalHits)
        .put("tab_hits", tabHits)
        .put("pinned_hits", pinnedHits)
        .put("team_hits", teamHits)
        .put(
            "device_hits",
            JSONArray().apply {
                deviceHits.forEach { (id, count) ->
                    put(JSONObject().put("device_id", id).put("device_name", "Device").put("hit_count", count))
                }
            }
        )
        .put(
            "remote_hits",
            JSONArray().apply {
                remoteHits.forEach { (id, count) ->
                    put(JSONObject().put("device_id", id).put("device_name", "Desk Rig").put("hit_count", count))
                }
            }
        )
        .put("remote_hit_total", remoteHitTotal)
}
