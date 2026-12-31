package org.unisync.android.ui

import android.net.Uri
import android.os.Looper
import androidx.lifecycle.ViewModel
import androidx.lifecycle.ViewModelProvider
import androidx.lifecycle.ViewModelStore
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.launch
import kotlinx.coroutines.runBlocking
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
import org.robolectric.RuntimeEnvironment
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import org.unisync.android.clipboard.ShareBatch
import org.unisync.android.clipboard.ShareCaptureDetails
import org.unisync.android.finishTestTransfers
import org.unisync.android.nativebridge.DetectedEntityKind
import org.unisync.android.nativebridge.OtpChannel
import org.unisync.android.nativebridge.PeerInfo
import org.unisync.android.nativebridge.SmartLens
import org.unisync.android.testFileOffer
import org.unisync.android.ui.screens.PatchField
import org.unisync.android.ui.screens.QuickShelfCodec
import org.unisync.android.ui.screens.QuickShelfController
import org.unisync.android.ui.screens.QuickShelfHostModel
import org.unisync.android.ui.screens.ShareFileTransport
import org.unisync.android.ui.screens.ShareSheetRepository
import org.unisync.android.ui.screens.ShelfCopyMode
import org.unisync.android.ui.screens.ShelfDevicePrefPatch
import org.unisync.android.ui.screens.ShelfDeviceSpaceRole
import org.unisync.android.ui.screens.ShelfQueryTabKind
import org.unisync.android.ui.screens.ShelfSpaceId
import org.unisync.android.ui.screens.ShelfSpaceScope
import org.unisync.android.ui.screens.ShelfTabKind
import org.unisync.android.ui.screens.ShelfTypeFilter
import org.unisync.android.ui.screens.ShelfWorkspaceTransport
import org.unisync.android.ui.screens.StoredShareResult
import org.unisync.android.ui.screens.TAB_ALL
import org.unisync.android.ui.screens.TAB_PINNED
import org.unisync.android.ui.screens.TAB_TEAM
import org.unisync.android.ui.screens.WorkspaceTransport
import org.unisync.android.ui.screens.defaultShelfColorSlot
import org.unisync.android.ui.screens.resolveShelfDeviceTint
import java.io.File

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
        private const val CLIP_IMAGE = "00000000-0000-4000-8000-000000000005"
        private const val CLIP_FILE = "00000000-0000-4000-8000-000000000006"
        private const val TEAM_ITEM_1 = "10000000-0000-4000-8000-000000000010"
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

        // shelf.prefs.set_device tri-state PatchField encoding: omitted vs null vs value
        val patchArgs = QuickShelfCodec.encodeSetDevicePrefArgs(
            ShelfDevicePrefPatch(
                deviceId = DEV_WORKSTATION.uppercase(),
                localAlias = PatchField.Value(null),
                colorSlot = PatchField.Value(3),
                isPinnedTab = PatchField.Value(true),
                pinOrder = PatchField.Unchanged,
                isHidden = PatchField.Unchanged,
                orderIndex = PatchField.Value(0),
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
                localAlias = PatchField.Value("Pocket"),
                colorSlot = PatchField.Value(5),
                isHidden = PatchField.Value(true)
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
        controller.toggleSelectClip(CLIP_PAGE_2)
        controller.selectTab(DEV_SELF)
        assertTrue(controller.uiState.value.selectedClipIds.isEmpty())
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
        var restoredOnPeer: String? = null
        var changedOnPeer: String? = null
        var switchToTeam: (suspend () -> Unit)? = null

        val transport = FakeTransport { op, args ->
            when (op) {
                "shelf.state" -> sampleStateJson(spacesEnabled = true, activeScope = "both", workSafe = false)
                "teams.list" -> JSONObject().put("teams", JSONArray())
                "shelf.query" -> sampleQueryJson(
                    tab = args.optString("tab", TAB_ALL),
                    spacesEnabled = true,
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
                        else -> "hydrated text"
                    }
                    JSONObject()
                        .put("copied", true)
                        .put("item_id", args.getString("item_id"))
                        .put("mode", mode)
                        .put("text", text)
                        .put("html", if (mode == "default") "<p>hydrated</p>" else JSONObject.NULL)
                        .put("sensitive", args.optBoolean("burn_otp", false))
                        .put("promoted", args.optBoolean("promote", true))
                        .put("burned", false)
                        .put("primary_type", "Text")
                }
                "workspace.visible" -> JSONObject().put("visible", args.getString("item_id") == restoredOnPeer)
                "shelf.clip.action" -> {
                    val action = args.getString("action")
                    if (action == "undo_delete") {
                        assertEquals(args.getString("item_id"), args.getJSONObject("undo_revision").getString("key"))
                        if (args.optString("item_id") == restoredOnPeer) error("Already restored")
                        switchToTeam?.invoke()
                    }
                    val ids = args.optJSONArray("item_ids") ?: JSONArray(listOf(args.optString("item_id", TEAM_ITEM_1)))
                    val revisions = JSONObject()
                    for (i in 0 until ids.length()) {
                        val id = ids.getString(i)
                        revisions.put(id, JSONObject().put("key", id))
                    }
                    JSONObject()
                        .put("ok", true)
                        .put("action", action)
                        .put("affected_count", if (action == "undo_delete" && args.optString("item_id") == changedOnPeer) 0 else ids.length())
                        .put("item_ids", ids)
                        .put("undo_revisions", revisions)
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
        controller.toggleSelectClip(CLIP_OTP)
        assertTrue(controller.uiState.value.selectedClipIds.isEmpty())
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

        val otp = QuickShelfCodec.parseShelfClip(sampleClipJson(CLIP_OTP, DEV_SELF, "My Phone", includeOtp = true))
        val failing = QuickShelfController(transport, clipboardWriter = { _, _, _ -> error("Write failed") })
        failing.loadInitial()
        assertNull(failing.copyClip(otp, burnOtp = true))
        assertFalse(transport.calls.any { it.args.optString("action") == "burn_otp" })
        val otpCopy = controller.copyClip(otp, burnOtp = true)
        assertTrue(otpCopy!!.burned)
        assertEquals(1, transport.calls.count { it.args.optString("action") == "burn_otp" })
        assertTrue(clipboardWrites.last().sensitive)

        // Delete & Undo restore
        controller.deleteClips(listOf(CLIP_WORK_TEXT), localOnly = true)
        assertTrue(transport.calls.last { it.operation == "shelf.clip.action" }.args.getBoolean("local_only"))
        assertEquals(listOf(CLIP_WORK_TEXT), controller.uiState.value.lastDeletedClipIds)
        controller.restoreDeletedClips()
        assertTrue(controller.uiState.value.lastDeletedClipIds.isEmpty())
        assertEquals("undo_delete", transport.calls.last { it.operation == "shelf.clip.action" }.args.getString("action"))
        controller.deleteClips(listOf(CLIP_PERSONAL_URL), localOnly = true)
        controller.deleteClips(listOf(CLIP_WORK_TEXT), localOnly = true)
        assertEquals(listOf(CLIP_PERSONAL_URL, CLIP_WORK_TEXT), controller.uiState.value.lastDeletedClipIds)

        controller.selectTab(TAB_TEAM)
        assertTrue(controller.uiState.value.lastDeletedClipIds.isEmpty())
        controller.selectTab(TAB_ALL)
        assertEquals(listOf(CLIP_PERSONAL_URL, CLIP_WORK_TEXT), controller.uiState.value.lastDeletedClipIds)

        restoredOnPeer = CLIP_PERSONAL_URL
        controller.restoreDeletedClips()
        assertTrue(controller.uiState.value.lastDeletedClipIds.isEmpty())
        assertEquals("Restored 1. 1 already in Clips." to false, feedbackLog.last())
        restoredOnPeer = null

        // A removal the engine may have cleaned up already must not block Undo for a later one.
        var clock = 0L
        val late = QuickShelfController(transport, now = { clock })
        late.loadInitial()
        late.deleteClips(listOf(CLIP_PERSONAL_URL), localOnly = true)
        clock = 60_000L
        late.deleteClips(listOf(CLIP_WORK_TEXT), localOnly = true)
        clock = 130_000L
        assertEquals(50, late.expireUndoOffers())
        assertEquals(listOf(CLIP_WORK_TEXT), late.uiState.value.lastDeletedClipIds)
        late.restoreDeletedClips()
        val lateUndo = transport.calls.last { it.operation == "shelf.clip.action" }.args
        assertEquals("undo_delete", lateUndo.getString("action"))
        assertEquals(CLIP_WORK_TEXT, lateUndo.getString("item_id"))

        controller.deleteClips(listOf(CLIP_WORK_TEXT, CLIP_PERSONAL_URL), localOnly = true)
        val batchDelete = transport.calls.last { it.operation == "shelf.clip.action" }.args
        assertEquals("delete_for_undo", batchDelete.getString("action"))
        assertEquals("both", batchDelete.getString("expected_scope"))
        assertTrue(batchDelete.getBoolean("local_only"))
        assertEquals(2, batchDelete.getJSONArray("item_ids").length())
        val beforeSwitch = transport.calls.count { it.args.optString("action") == "undo_delete" }
        switchToTeam = {
            controller.selectTab(TAB_TEAM)
            controller.selectTab(TAB_ALL)
        }
        controller.restoreDeletedClips()
        assertEquals(beforeSwitch + 1, transport.calls.count { it.args.optString("action") == "undo_delete" })
        switchToTeam = null
        assertEquals(listOf(CLIP_PERSONAL_URL), controller.uiState.value.lastDeletedClipIds)
        changedOnPeer = CLIP_PERSONAL_URL
        controller.restoreDeletedClips()
        assertTrue(controller.uiState.value.lastDeletedClipIds.isEmpty())
        assertTrue(feedbackLog.last().second)
        controller.deleteClips(listOf(CLIP_WORK_TEXT), localOnly = false)
        assertFalse(transport.calls.last { it.operation == "shelf.clip.action" }.args.getBoolean("local_only"))

        // Space move, bridge, sync_to_peer, keep_offline, edit_text, set_tags
        controller.moveClipSpace(listOf(CLIP_PERSONAL_URL), ShelfSpaceId.WORK)
        controller.bridgeClipOnce(CLIP_WORK_TEXT, ShelfSpaceId.PERSONAL, ttlSecs = 900L)
        controller.syncClipsToPeer(listOf(CLIP_WORK_TEXT), DEV_WORKSTATION, "Desk Rig")
        controller.keepClipOffline(CLIP_WORK_TEXT)
        controller.editClipText(CLIP_WORK_TEXT, "updated synthetic body")
        controller.setClipTags(CLIP_WORK_TEXT, listOf("release", "  notes ", "release"))

        val actionOps = transport.calls.filter { it.operation == "shelf.clip.action" }.map { it.args.getString("action") }
        assertTrue(actionOps.containsAll(listOf("delete_for_undo", "undo_delete", "move_space", "bridge_space", "sync_to_peer", "keep_offline", "edit_text", "set_tags")))
        val tagsCall = transport.calls.last { it.operation == "shelf.clip.action" && it.args.getString("action") == "set_tags" }
        assertEquals(2, tagsCall.args.getJSONArray("tags").length())

        val callsBeforeTeam = transport.calls.size
        controller.selectTab(TAB_TEAM)
        assertTrue(controller.uiState.value.visibleClips.isEmpty())
        assertEquals(callsBeforeTeam, transport.calls.size)
    }

    // -------------------------------------------------------------------------
    // 6. Spaces Work Safe Lock & Guards
    // -------------------------------------------------------------------------

    @Test
    fun spacesWorkSafeLocksPersonalClipsAndMutations() = runBlocking {
        var workSafe = true
        var activeScope = "work"
        val feedback = mutableListOf<Pair<String, Boolean>>()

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
                        // Defense-in-depth: even if a personal clip slipped through, client hides it under work_safe!
                        sampleClipJson(CLIP_PERSONAL_URL, DEV_SELF, "My Phone", spaceId = "personal")
                    ),
                    teamItems = listOf(sampleTeamInboxItemJson(TEAM_ITEM_1, DEV_TEAM_A))
                )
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
                    .put("item_ids", JSONArray(listOf(args.getString("item_id"))))
                    .put("undo_revisions", JSONObject().put(args.getString("item_id"), JSONObject()))
                else -> JSONObject()
            }
        }

        val controller = QuickShelfController(
            transport = transport,
            onFeedback = { msg, err -> feedback.add(msg to err) }
        )
        controller.loadInitial()

        // Client-side Spaces defense-in-depth strictly hides Personal clip under Work Safe
        assertEquals(listOf(CLIP_WORK_TEXT), controller.uiState.value.visibleClips.map { it.id })

        // Attempting to cycle space or switch to Personal while work_safe=true is rejected without hitting backend
        assertNull(controller.cycleSpaceScope())
        assertNull(controller.setSpaces(activeScope = ShelfSpaceScope.PERSONAL))
        assertTrue(feedback.any { it.second && it.first.contains("Work Safe") })
        assertFalse(transport.calls.any { it.operation == "shelf.spaces.set" })

        // Attempting to copy or move/bridge a Personal clip while work_safe=true is blocked
        val personalClip = QuickShelfCodec.parseShelfClip(sampleClipJson(CLIP_PERSONAL_URL, DEV_SELF, "My Phone", spaceId = "personal"))
        assertNull(controller.copyClip(personalClip))
        assertNull(controller.moveClipSpace(listOf(CLIP_WORK_TEXT), ShelfSpaceId.PERSONAL))
        assertNull(controller.bridgeClipOnce(CLIP_WORK_TEXT, ShelfSpaceId.PERSONAL))

        controller.toggleSelectClip(CLIP_WORK_TEXT)
        assertTrue(controller.uiState.value.selectedClipIds.isNotEmpty())
        // Atomic unlock + switch to personal + device role update in one call (contract addendum #10)
        val unlocked = controller.setSpaces(
            workSafe = false,
            activeScope = ShelfSpaceScope.PERSONAL,
            deviceId = DEV_WORKSTATION,
            deviceRole = ShelfDeviceSpaceRole.DUAL
        )
        assertNotNull(unlocked)
        assertFalse(unlocked!!.workSafe)
        assertTrue(controller.uiState.value.selectedClipIds.isEmpty())
        assertEquals(listOf(CLIP_PERSONAL_URL), controller.uiState.value.visibleClips.map { it.id })
        assertEquals(ShelfSpaceScope.PERSONAL, unlocked.effectiveScope)
        val setSpacesCall = transport.calls.last { it.operation == "shelf.spaces.set" }
        assertEquals(DEV_WORKSTATION, setSpacesCall.args.getString("device_id"))
        assertEquals("dual", setSpacesCall.args.getString("device_role"))

        // Reload both tab metadata and clips from the persisted scope.
        val before = transport.calls.count { it.operation == "shelf.state" }
        val refreshed = controller.refreshSpaces()
        assertEquals(ShelfSpaceScope.PERSONAL, refreshed?.effectiveScope)
        assertEquals(before + 1, transport.calls.count { it.operation == "shelf.state" })

        val beforeStale = transport.calls.size
        assertNull(controller.deleteClips(listOf(CLIP_PERSONAL_URL), localOnly = true, space = ShelfSpaceScope.WORK))
        assertEquals(beforeStale, transport.calls.size)
        controller.deleteClips(listOf(CLIP_PERSONAL_URL), localOnly = true, confirmed = false)
        val unconfirmed = transport.calls.last { it.operation == "shelf.clip.action" }.args
        assertEquals("delete_unconfirmed", unconfirmed.getString("action"))
        assertEquals("personal", unconfirmed.getString("expected_scope"))
        assertEquals(listOf(CLIP_PERSONAL_URL), controller.uiState.value.lastDeletedClipIds)
        controller.setSpaces(activeScope = ShelfSpaceScope.WORK)
        assertTrue(controller.uiState.value.lastDeletedClipIds.isEmpty())
        controller.restoreDeletedClips()
        assertFalse(transport.calls.any { it.args.optString("action") == "undo_delete" })
        controller.setSpaces(activeScope = ShelfSpaceScope.PERSONAL)
        assertEquals(listOf(CLIP_PERSONAL_URL), controller.uiState.value.lastDeletedClipIds)
        controller.restoreDeletedClips()
        assertTrue(controller.uiState.value.lastDeletedClipIds.isEmpty())
    }

    // -------------------------------------------------------------------------
    // 7. Error Recovery & Graceful `teams.list` Failure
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

    @Test
    fun olderQueryCannotReplaceNewerTab() = runBlocking {
        val waiting = CompletableDeferred<Unit>()
        val resume = CompletableDeferred<Unit>()
        val transport = ShelfWorkspaceTransport { op, args ->
            when (op) {
                "shelf.state" -> sampleStateJson(spacesEnabled = false)
                "shelf.query" -> {
                    val tab = args.getString("tab")
                    if (tab == TAB_PINNED) {
                        waiting.complete(Unit)
                        resume.await()
                    }
                    sampleQueryJson(tab = tab, items = listOf(sampleClipJson(
                        if (tab == TAB_PINNED) CLIP_PAGE_2 else CLIP_WORK_TEXT, DEV_SELF, "Test"
                    )))
                }
                else -> JSONObject()
            }
        }
        val controller = QuickShelfController(transport)
        controller.loadInitial()
        val previous = launch { controller.selectTab(TAB_PINNED) }
        waiting.await()
        controller.selectTab(TAB_ALL)
        resume.complete(Unit)
        previous.join()
        assertEquals(CLIP_WORK_TEXT, controller.uiState.value.visibleClips.single().id)
    }

    @Test
    fun bridgeRequiresLiveGrantAndNeverOverridesWorkSafe() {
        val clip = QuickShelfCodec.parseShelfClip(sampleClipJson(
            CLIP_PERSONAL_URL, DEV_SELF, "Test", isBridged = true, bridgedExpiresAtMs = 100L
        ))
        val scope = QuickShelfCodec.parseSpacesInfo(sampleSpacesJson(enabled = true, activeScope = "work"))
        assertEquals(1, QuickShelfCodec.enforceSpacesVisibility(listOf(clip), scope, 99L).size)
        assertTrue(QuickShelfCodec.enforceSpacesVisibility(listOf(clip), scope, 100L).isEmpty())
        assertTrue(QuickShelfCodec.enforceSpacesVisibility(listOf(clip), scope.copy(workSafe = true), 99L).isEmpty())
    }

    // -------------------------------------------------------------------------
    // 8. Quick Shelf Send-to-Device Direct Original File Offers & Config Changes
    // -------------------------------------------------------------------------

    @Test
    fun sendToDeviceSendsOriginalBytesOnlyToSelectedPeerForImagesAndFilesWhileKeepingPureTextSync() = runBlocking {
        val context = RuntimeEnvironment.getApplication()
        val macPeer = PeerInfo(DEV_WORKSTATION, "Desk Rig", "macos", isSelf = false, connected = true, transportTier = null)
        val tabletPeer = PeerInfo(DEV_PERSONAL_TABLET, "Home Tablet", "ios", isSelf = false, connected = true, transportTier = null)
        val sentOffers = mutableListOf<Triple<String, List<String>, List<String>>>()
        val workspaceSyncs = mutableListOf<String>()
        val feedback = mutableListOf<Pair<String, Boolean>>()
        var acknowledgeText = true
        var shelfConfirmedCount = 1
        var unavailableId: String? = null
        var offerResponse: JSONObject? = null
        var workSafe = false

        val shareRepo = ShareSheetRepository(
            transport = WorkspaceTransport { op, args ->
                check(op == "workspace.sync")
                workspaceSyncs.add("${args.getString("item_id")}/${args.getString("device_id")}")
                JSONObject().put("acknowledged", acknowledgeText)
            },
            files = ShareFileTransport(
                paired = { listOf(macPeer, tabletPeer) },
                originals = { ctx, item ->
                    check(item.id != unavailableId)
                    val dir = File(ctx.filesDir, "shelf-${item.id}").apply { mkdirs() }
                    val name = if (item.primaryType == "Image") "Capture.png" else "Spec.pdf"
                    listOf(Uri.fromFile(File(dir, name).apply { writeText("bytes-${item.id}") }))
                },
                visible = { true },
                send = { deviceId, paths, _, itemIds ->
                    sentOffers.add(Triple(deviceId, paths.map { File(it).readText() }, itemIds))
                    offerResponse ?: testFileOffer(deviceId, "shelf-offer-$deviceId")
                },
                awaitEngine = { true }
            )
        )

        val transport = FakeTransport { op, args ->
            when (op) {
                "shelf.state" -> sampleStateJson(spacesEnabled = workSafe, activeScope = if (workSafe) "work" else "both", workSafe = workSafe)
                "teams.list" -> JSONObject().put("teams", JSONArray())
                "shelf.query" -> sampleQueryJson(
                    tab = args.optString("tab", TAB_ALL),
                    spacesEnabled = workSafe,
                    effectiveSpace = if (workSafe) "work" else "both",
                    workSafe = workSafe,
                    items = listOf(
                        sampleClipJson(CLIP_IMAGE, DEV_SELF, "My Phone", primaryType = "Image", previewText = "", spaceId = "personal"),
                        sampleClipJson(CLIP_FILE, DEV_SELF, "My Phone", primaryType = "File", previewText = "Spec.pdf", spaceId = "work"),
                        sampleClipJson(CLIP_WORK_TEXT, DEV_SELF, "My Phone", primaryType = "Text", previewText = "Release notes", spaceId = "work")
                    )
                )
                "shelf.clip.action" -> JSONObject()
                    .put("ok", true)
                    .put("action", args.getString("action"))
                    .put("affected_count", 1)
                    .put("item_ids", JSONArray(listOf(args.optString("item_id", CLIP_WORK_TEXT))))
                    .put("confirmed_count", shelfConfirmedCount)
                else -> JSONObject()
            }
        }

        val controller = QuickShelfController(
            transport = transport,
            onFeedback = { msg, isError -> feedback.add(msg to isError) },
            directShare = { items, peer ->
                shareRepo.sendCircle(context, ShareBatch(items.map { ShareCaptureDetails(it, null) }), listOf(peer), "")
            }
        )
        try {
            controller.loadInitial()

            // Single image goes as original bytes ONLY to the chosen peer, never via shelf sync_to_peer.
            assertNotNull(controller.syncClipsToPeer(listOf(CLIP_IMAGE), DEV_WORKSTATION, "Desk Rig", macPeer))
            assertEquals(1, sentOffers.size)
            assertEquals(DEV_WORKSTATION, sentOffers.single().first)
            assertEquals(listOf("bytes-$CLIP_IMAGE"), sentOffers.single().second)
            assertEquals(listOf(CLIP_IMAGE), sentOffers.single().third)
            assertTrue(transport.calls.none { it.operation == "shelf.clip.action" && it.args.optString("action") == "sync_to_peer" })
            assertEquals(false, feedback.last().second)
            assertTrue(feedback.last().first.contains("Desk Rig"))

            // Single file attachment also uses direct original bytes.
            assertNotNull(controller.syncClipsToPeer(listOf(CLIP_FILE), DEV_WORKSTATION, "Desk Rig", macPeer))
            assertEquals(2, sentOffers.size)
            assertEquals(listOf("bytes-$CLIP_FILE"), sentOffers.last().second)

            // Pure text keeps using the existing shelf sync_to_peer path unchanged.
            assertNotNull(controller.syncClipsToPeer(listOf(CLIP_WORK_TEXT), DEV_WORKSTATION, "Desk Rig", macPeer))
            assertEquals(2, sentOffers.size)
            assertTrue(transport.calls.any { it.operation == "shelf.clip.action" && it.args.optString("action") == "sync_to_peer" })

            // Mixed selection: missing original preserves BOTH image and text in selection without sending either.
            sentOffers.clear()
            workspaceSyncs.clear()
            controller.toggleSelectClip(CLIP_IMAGE)
            controller.toggleSelectClip(CLIP_WORK_TEXT)
            unavailableId = CLIP_IMAGE
            assertNull(controller.syncClipsToPeer(listOf(CLIP_IMAGE, CLIP_WORK_TEXT), DEV_WORKSTATION, "Desk Rig", macPeer))
            assertTrue(sentOffers.isEmpty())
            assertTrue(workspaceSyncs.isEmpty())
            assertEquals(true, feedback.last().second)
            assertEquals(listOf(CLIP_IMAGE, CLIP_WORK_TEXT), controller.uiState.value.selectedClipIds)

            // Mixed selection: image offered + companion text unacked narrows selection to ONLY missing text.
            unavailableId = null
            acknowledgeText = false
            assertNull(controller.syncClipsToPeer(listOf(CLIP_IMAGE, CLIP_WORK_TEXT), DEV_WORKSTATION, "Desk Rig", macPeer))
            assertEquals(1, sentOffers.size)
            assertEquals(listOf("$CLIP_WORK_TEXT/$DEV_WORKSTATION"), workspaceSyncs)
            assertEquals(true, feedback.last().second)
            assertEquals(listOf(CLIP_WORK_TEXT), controller.uiState.value.selectedClipIds)

            // The action can succeed without an acknowledgment. Keep the text selected for another retry.
            shelfConfirmedCount = 0
            assertNull(controller.syncClipsToPeer(controller.uiState.value.selectedClipIds, DEV_WORKSTATION, "Desk Rig", macPeer))
            assertEquals(listOf(CLIP_WORK_TEXT), controller.uiState.value.selectedClipIds)
            assertEquals(true, feedback.last().second)

            // A confirmed text retry clears the selection without offering the image again.
            shelfConfirmedCount = 1
            assertNotNull(controller.syncClipsToPeer(controller.uiState.value.selectedClipIds, DEV_WORKSTATION, "Desk Rig", macPeer))
            assertEquals(1, sentOffers.size)
            assertTrue(controller.uiState.value.selectedClipIds.isEmpty())

            // Unconfirmed file offer reports honest error feedback rather than success.
            offerResponse = JSONObject().put("ok", true).put("unconfirmed", true)
            assertNull(controller.syncClipsToPeer(listOf(CLIP_IMAGE), DEV_WORKSTATION, "Desk Rig", macPeer))
            assertEquals(true, feedback.last().second)
            assertTrue(feedback.last().first.contains("Check recent transfers before retrying"))

            // Work Safe blocks sending a Personal image clip before touching file transport.
            offerResponse = null
            sentOffers.clear()
            workSafe = true
            controller.loadInitial()
            assertNull(controller.syncClipsToPeer(listOf(CLIP_IMAGE), DEV_WORKSTATION, "Desk Rig", macPeer))
            assertTrue(sentOffers.isEmpty())
            assertEquals(true, feedback.last().second)
            assertTrue(feedback.last().first.contains("Space"))
        } finally {
            finishTestTransfers(context)
        }
    }

    @Test
    fun refreshKeepsRetryableClipsOnLaterPagesInQueryOrderUntilTheyDisappear() = runBlocking {
        val mac = PeerInfo(DEV_WORKSTATION, "Desk Rig", "macos", false, true, null)
        var textPresent = true
        val transport = FakeTransport { op, args ->
            when (op) {
                "shelf.state" -> sampleStateJson(spacesEnabled = false)
                "teams.list" -> JSONObject().put("teams", JSONArray())
                "shelf.query" -> if (args.optString("cursor") == "next") {
                    sampleQueryJson(
                        tab = TAB_ALL,
                        items = listOfNotNull(
                            sampleClipJson(CLIP_PAGE_2, DEV_SELF, "Phone"),
                            sampleClipJson(CLIP_WORK_TEXT, DEV_SELF, "Phone", previewText = "Retry this").takeIf { textPresent }
                        )
                    )
                } else {
                    sampleQueryJson(
                        tab = TAB_ALL,
                        items = listOf(sampleClipJson(CLIP_IMAGE, DEV_SELF, "Phone", primaryType = "Image")),
                        nextCursor = "next", hasMore = true
                    )
                }
                else -> error(op)
            }
        }
        val controller = QuickShelfController(transport = transport, directShare = { _, peer ->
            StoredShareResult(
                message = "Partial delivery",
                offeredFilePeers = setOf(peer.deviceId),
                unacknowledgedText = setOf(CLIP_WORK_TEXT),
                unacknowledgedTextByPeer = mapOf(peer.deviceId to setOf(CLIP_WORK_TEXT))
            )
        })
        controller.loadInitial()
        controller.loadMore()
        controller.toggleSelectClip(CLIP_IMAGE)
        controller.toggleSelectClip(CLIP_WORK_TEXT)

        assertNull(controller.syncClipsToPeer(listOf(CLIP_IMAGE, CLIP_WORK_TEXT), mac.deviceId, mac.deviceName, mac))
        controller.loadInitial() // The retained controller reloads when the screen is recreated.
        assertEquals(listOf(CLIP_WORK_TEXT), controller.uiState.value.selectedClipIds)
        assertEquals(listOf(CLIP_IMAGE, CLIP_PAGE_2, CLIP_WORK_TEXT), controller.uiState.value.visibleClips.map { it.id })
        assertEquals("Retry this", controller.uiState.value.visibleClips.last().pasteItem.previewText)

        textPresent = false
        controller.refresh()
        assertTrue(controller.uiState.value.selectedClipIds.isEmpty())
        assertEquals(listOf(CLIP_IMAGE, CLIP_PAGE_2), controller.uiState.value.visibleClips.map { it.id })
    }

    private fun settleMainLooper(done: () -> Boolean) {
        repeat(500) {
            shadowOf(Looper.getMainLooper()).idle()
            if (done()) return
            Thread.sleep(10)
        }
        error("Quick Shelf operation did not finish")
    }

    @Test
    fun quickShelfHostModelPreservesInFlightImageSendAndFeedbackAcrossConfigurationChange() {
        val context = RuntimeEnvironment.getApplication()
        val macPeer = PeerInfo(DEV_WORKSTATION, "Desk Rig", "macos", isSelf = false, connected = true, transportTier = null)
        val started = CompletableDeferred<Unit>()
        val release = CompletableDeferred<Unit>()
        val sentPeers = mutableListOf<String>()

        val shareRepo = ShareSheetRepository(
            transport = WorkspaceTransport { _, _ -> JSONObject().put("acknowledged", true) },
            files = ShareFileTransport(
                paired = { listOf(macPeer) },
                originals = { ctx, item ->
                    started.complete(Unit)
                    release.await()
                    val dir = File(ctx.filesDir, "host-${item.id}").apply { mkdirs() }
                    listOf(Uri.fromFile(File(dir, "Capture.png").apply { writeText("original-${item.id}") }))
                },
                visible = { true },
                send = { deviceId, _, _, _ ->
                    synchronized(sentPeers) { sentPeers.add(deviceId) }
                    testFileOffer(deviceId, "host-offer-$deviceId")
                },
                awaitEngine = { true }
            )
        )
        val transport = FakeTransport { op, args ->
            when (op) {
                "shelf.state" -> sampleStateJson(spacesEnabled = false)
                "teams.list" -> JSONObject().put("teams", JSONArray())
                "shelf.query" -> sampleQueryJson(
                    tab = args.optString("tab", TAB_ALL),
                    items = listOf(sampleClipJson(CLIP_IMAGE, DEV_SELF, "My Phone", primaryType = "Image", previewText = ""))
                )
                else -> JSONObject()
            }
        }

        val store = ViewModelStore()
        fun model() = ViewModelProvider(store, object : ViewModelProvider.Factory {
            @Suppress("UNCHECKED_CAST")
            override fun <T : ViewModel> create(modelClass: Class<T>): T =
                QuickShelfHostModel(transport = transport, shareRepository = shareRepo) as T
        })[QuickShelfHostModel::class.java]

        try {
            val first = model()
            first.attach(context)
            runBlocking { first.controller.loadInitial() }
            first.sendToPeer(listOf(CLIP_IMAGE), macPeer)
            settleMainLooper { started.isCompleted }

            // Recreate ViewModel lookup as happens on Activity configuration change.
            val recreated = model()
            assertSame(first.controller, recreated.controller)
            assertTrue(recreated.controller.uiState.value.sendingToPeer)

            release.complete(Unit)
            settleMainLooper { recreated.pendingFeedback.value != null }
            val feedback = checkNotNull(recreated.pendingFeedback.value)
            assertFalse(feedback.isError)
            assertTrue(feedback.message.contains("Desk Rig"))
            assertEquals(listOf(DEV_WORKSTATION), synchronized(sentPeers) { sentPeers.toList() })
            recreated.feedbackShown(feedback.id)
            assertNull(recreated.pendingFeedback.value)
        } finally {
            release.complete(Unit)
            store.clear()
            finishTestTransfers(context)
        }
    }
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
            .put("unread_team_inbox_count", 1)
            .put("pinned_count", 1)
            .put("total_personal_clips", 15)
            .put("spaces", spaces)
            .put("spaces_enabled", spacesEnabled)
            .put("active_space", activeScope)
            .put("effective_space", spaces.getString("effective_scope"))
            .put("work_safe", workSafe)
            .put("prefs", prefs)
    }

    @Test
    fun `generic pinned previews exclude verification codes while retaining ordinary pins`() {
        val otp = QuickShelfCodec.parseShelfClip(sampleClipJson(
            CLIP_OTP, DEV_SELF, "My Phone", previewText = "123456", isPinned = true, includeOtp = true
        )).pasteItem
        val text = QuickShelfCodec.parseShelfClip(sampleClipJson(
            CLIP_WORK_TEXT, DEV_SELF, "My Phone", isPinned = true
        )).pasteItem
        assertTrue(otp.isOtp)
        assertEquals(listOf(text), quickShelfPreviews(listOf(otp, text)))
        assertTrue(quickShelfPreviews(listOf(otp)).isEmpty())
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
        put("expires_at_ms", if (includeOtp) System.currentTimeMillis() + 300_000L else JSONObject.NULL)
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
