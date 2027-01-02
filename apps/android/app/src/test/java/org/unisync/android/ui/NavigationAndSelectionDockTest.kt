package org.unisync.android.ui

import androidx.activity.compose.LocalOnBackPressedDispatcherOwner
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.material3.Scaffold
import androidx.compose.material3.SnackbarHostState
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.test.SemanticsMatcher
import androidx.compose.ui.test.assert
import androidx.compose.ui.test.assertCountEquals
import androidx.compose.ui.test.assertHeightIsAtLeast
import androidx.compose.ui.test.assertIsDisplayed
import androidx.compose.ui.test.assertIsEnabled
import androidx.compose.ui.test.assertIsNotEnabled
import androidx.compose.ui.test.assertIsNotSelected
import androidx.compose.ui.test.assertIsOff
import androidx.compose.ui.test.assertIsOn
import androidx.compose.ui.test.assertIsSelected
import androidx.compose.ui.test.assertWidthIsAtLeast
import androidx.compose.ui.test.getUnclippedBoundsInRoot
import androidx.compose.ui.test.junit4.createComposeRule
import androidx.compose.ui.test.onAllNodesWithContentDescription
import androidx.compose.ui.test.onAllNodesWithText
import androidx.compose.ui.test.onNodeWithContentDescription
import androidx.compose.ui.test.onNodeWithTag
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import androidx.compose.ui.unit.Density
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.cancel
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config
import org.unisync.android.nativebridge.EngineStatus
import org.unisync.android.nativebridge.OtpChannel
import org.unisync.android.nativebridge.OtpInfo
import org.unisync.android.nativebridge.PeerInfo
import org.unisync.android.nativebridge.SmartLens
import org.unisync.android.testClip
import org.unisync.android.ui.components.DockNavigationLogic
import org.unisync.android.ui.components.DockTab
import org.unisync.android.ui.components.FloatingDock
import org.unisync.android.ui.components.dockClearance
import org.unisync.android.ui.components.FloatingNavRail
import org.unisync.android.ui.screens.ClipboardScreen
import org.unisync.android.ui.screens.SelectionActionDock
import org.unisync.android.ui.state.ClipActions
import org.unisync.android.ui.state.ClipDropState
import org.unisync.android.ui.state.ClipFilter
import org.unisync.android.ui.state.DropTarget
import org.unisync.android.ui.state.DropTargetKind
import org.unisync.android.ui.state.E2eeChipModel
import org.unisync.android.ui.state.E2eeState
import org.unisync.android.ui.state.spokenSummary
import org.unisync.android.ui.theme.AccentName
import org.unisync.android.ui.theme.ThemeMode
import org.unisync.android.ui.theme.UniSyncPrefsState
import org.unisync.android.ui.theme.UniSyncTheme

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [35], qualifiers = "w411dp-h840dp-xxhdpi")
class NavigationAndSelectionDockTest {

    @get:Rule
    val compose = createComposeRule()

    private val scope = CoroutineScope(Job() + Dispatchers.Main)

    @After
    fun tearDown() {
        scope.cancel()
    }

    @Test
    fun clipsShowsActiveSpaceAndOpensSpacesWhenTapped() {
        var activeSpace by mutableStateOf<String?>(null)
        var destination: WorkspacePage? = null
        compose.setContent {
            UniSyncTheme(themeMode = ThemeMode.LIGHT, accent = AccentName.INDIGO) {
                ClipboardScreen(
                    items = emptyList(),
                    status = null,
                    query = "",
                    onQueryChange = {},
                    filter = ClipFilter.ALL,
                    onFilterChange = {},
                    selectedPeerId = null,
                    onPeerChange = {},
                    loading = false,
                    loadFailed = false,
                    hasMore = false,
                    onLoadMore = {},
                    pendingRemovalCount = 0,
                    pendingSecondsLeft = 0,
                    nowMs = 0,
                    actions = remember { syntheticActions() },
                    onUndoRemovals = {},
                    activeSpace = activeSpace,
                    onWorkspace = { page, _ -> destination = page },
                    onRequestDelete = {}
                )
            }
        }

        compose.onAllNodesWithText("Space: ", substring = true).assertCountEquals(0)
        compose.runOnIdle { activeSpace = "Work" }
        compose.onNodeWithText("Space: Work").assertIsDisplayed().performClick()
        compose.runOnIdle {
            assertEquals(WorkspacePage.SPACES, destination)
            activeSpace = null
        }
        compose.onNodeWithText("Space: Work").assertDoesNotExist()
    }

    @Test
    fun scrolledTopBarShowsDividerBelowItsControls() {
        var scrolled by mutableStateOf(false)
        compose.setContent {
            UniSyncTheme(themeMode = ThemeMode.LIGHT, accent = AccentName.INDIGO) {
                Column {
                    UniSyncTopBar(
                        chip = E2eeChipModel(E2eeState.ONLINE, "E2EE · 1 online", "Encrypted"),
                        scrolled = scrolled,
                        onChipClick = {},
                        hideContent = {},
                        onCaptureNow = null
                    )
                    Box(Modifier.size(48.dp).testTag("below-top-bar"))
                }
            }
        }

        compose.onNodeWithTag("top-bar-divider").assertDoesNotExist()
        compose.runOnIdle { scrolled = true }
        val divider = compose.onNodeWithTag("top-bar-divider").assertIsDisplayed().getUnclippedBoundsInRoot()
        val hideButton = compose.onNodeWithContentDescription("Hide content").getUnclippedBoundsInRoot()
        val content = compose.onNodeWithTag("below-top-bar").getUnclippedBoundsInRoot()
        assertTrue(divider.top >= hideButton.bottom)
        assertEquals(content.top, divider.bottom)
    }

    private fun syntheticActions(): ClipActions {
        val context = RuntimeEnvironment.getApplication()
        return ClipActions(
            context = context,
            scope = scope,
            snackbar = SnackbarHostState(),
            prefs = UniSyncPrefsState(context),
            hasWindowFocus = { true }
        ) { _, _ -> }
    }

    private fun syntheticPeers(): List<PeerInfo> = listOf(
        PeerInfo("self", "This Phone", "android", isSelf = true, connected = true, transportTier = "local"),
        PeerInfo("mac", "Mac Studio", "macos", isSelf = false, connected = true, transportTier = "lan"),
        PeerInfo("pc", "Offline PC", "windows", isSelf = false, connected = false, transportTier = null)
    )

    @Test
    fun floatingDockSpansComfortablyWith48dpTargetsAndTalkBackRolesInLightAndDarkThemes() {
        var selected by mutableStateOf(DockTab.CLIPS)
        var themeMode by mutableStateOf(ThemeMode.LIGHT)
        var shelfOpened = 0

        compose.setContent {
            UniSyncTheme(themeMode = themeMode, accent = AccentName.INDIGO) {
                Box(Modifier.width(379.dp)) {
                    FloatingDock(
                        selected = selected,
                        onSelect = { selected = it },
                        onOpenShelf = { shelfOpened++ },
                        shelfBadge = 3
                    )
                }
            }
        }

        val dockBounds = compose.onNodeWithTag("floating-nav-dock").assertIsDisplayed().getUnclippedBoundsInRoot()
        assertTrue(
            "Floating dock should span comfortably instead of shrinking undersized (was ${dockBounds.right - dockBounds.left})",
            (dockBounds.right - dockBounds.left) >= 340.dp
        )

        listOf("Clips", "Codes", "Transfers", "Settings").forEach { label ->
            compose.onNodeWithText(label)
                .assertIsDisplayed()
                .assertWidthIsAtLeast(48.dp)
                .assertHeightIsAtLeast(48.dp)
                .assert(SemanticsMatcher.expectValue(SemanticsProperties.Role, Role.Tab))
        }
        compose.onNodeWithText("Clips").assertIsSelected()
        compose.onNodeWithText("Codes").assertIsNotSelected()

        compose.onNodeWithText("More")
            .assertIsDisplayed()
            .assertWidthIsAtLeast(48.dp)
            .assertHeightIsAtLeast(48.dp)
            .assert(SemanticsMatcher.expectValue(SemanticsProperties.Role, Role.Button))
            .assert(SemanticsMatcher.expectValue(SemanticsProperties.StateDescription, "3 waiting"))

        compose.onNodeWithText("Transfers").performClick()
        assertEquals(DockTab.TRANSFERS, selected)
        compose.onNodeWithText("Transfers").assertIsSelected()

        compose.onNodeWithText("More").performClick()
        assertEquals(1, shelfOpened)

        // Switch to Dark theme and verify every destination stays displayed and interactive.
        themeMode = ThemeMode.DARK
        compose.waitForIdle()
        compose.onNodeWithText("Settings").performClick()
        assertEquals(DockTab.SETTINGS, selected)
        compose.onNodeWithText("Settings").assertIsSelected()
    }

    @Test
    @Config(sdk = [35], qualifiers = "w320dp-h568dp-xxhdpi")
    fun ultraNarrow320dpPhoneKeepsAllFiveDockAndSelectionItemsVisibleWithoutClipping() {
        val sampleClip = testClip("Compact phone clip", id = "c-320")
        compose.setContent {
            UniSyncTheme(themeMode = ThemeMode.LIGHT, accent = AccentName.VIOLET) {
                Column(Modifier.width(296.dp)) {
                    FloatingDock(
                        selected = DockTab.TRANSFERS,
                        onSelect = {},
                        onOpenShelf = {},
                        shelfBadge = 1
                    )
                    SelectionActionDock(
                        clips = listOf(sampleClip),
                        peers = syntheticPeers(),
                        onCopy = {},
                        onShare = {},
                        onSetPinned = {},
                        onDelete = {},
                        onSendTo = {},
                        onSendToTeam = {}
                    )
                }
            }
        }

        val navBounds = compose.onNodeWithTag("floating-nav-dock").getUnclippedBoundsInRoot()
        listOf("Clips", "Codes", "Transfers", "Settings", "More").forEach { label ->
            val node = compose.onNodeWithText(label).assertIsDisplayed()
            node.assertWidthIsAtLeast(48.dp).assertHeightIsAtLeast(48.dp)
            assertTrue("$label fits inside 320dp nav dock", node.getUnclippedBoundsInRoot().right <= navBounds.right + 1.dp)
        }

        val selBounds = compose.onNodeWithTag("selection-action-dock").getUnclippedBoundsInRoot()
        listOf(
            "Copy selected clips",
            "Share selected clips",
            "Pin selected clips",
            "Delete selected clips",
            "More for selected clips"
        ).forEach { desc ->
            val node = compose.onNodeWithContentDescription(desc).assertIsDisplayed()
            node.assertWidthIsAtLeast(48.dp).assertHeightIsAtLeast(48.dp)
            assertTrue("$desc fits inside 320dp selection dock", node.getUnclippedBoundsInRoot().right <= selBounds.right + 1.dp)
        }
    }

    @Test
    @Config(sdk = [35], qualifiers = "w360dp-h740dp-xxhdpi")
    fun narrowWidthAt200PercentDynamicTextKeepsAllNavAndSelectionActionsVisibleAnd48dp() {
        val sampleClip = testClip("Release checklist", id = "clip-1")
        compose.setContent {
            CompositionLocalProvider(LocalDensity provides Density(density = 2f, fontScale = 2.0f)) {
                UniSyncTheme(themeMode = ThemeMode.DARK, accent = AccentName.TEAL) {
                    Column(Modifier.width(336.dp)) {
                        FloatingDock(
                            selected = DockTab.CLIPS,
                            onSelect = {},
                            onOpenShelf = {},
                            shelfBadge = 2
                        )
                        SelectionActionDock(
                            clips = listOf(sampleClip),
                            peers = syntheticPeers(),
                            onCopy = {},
                            onShare = {},
                            onSetPinned = {},
                            onDelete = {},
                            onSendTo = {},
                            onSendToTeam = {}
                        )
                    }
                }
            }
        }

        val navDockBounds = compose.onNodeWithTag("floating-nav-dock").getUnclippedBoundsInRoot()
        listOf("Clips", "Codes", "Transfers", "Settings", "More").forEach { label ->
            val node = compose.onNodeWithText(label).assertIsDisplayed()
            node.assertWidthIsAtLeast(48.dp).assertHeightIsAtLeast(48.dp)
            val bounds = node.getUnclippedBoundsInRoot()
            assertTrue("$label should stay inside narrow nav dock", bounds.right <= navDockBounds.right + 1.dp)
        }

        val selectionDockBounds = compose.onNodeWithTag("selection-action-dock").getUnclippedBoundsInRoot()
        listOf(
            "Copy selected clips",
            "Share selected clips",
            "Pin selected clips",
            "Delete selected clips",
            "More for selected clips"
        ).forEach { desc ->
            val node = compose.onNodeWithContentDescription(desc).assertIsDisplayed()
            node.assertWidthIsAtLeast(48.dp).assertHeightIsAtLeast(48.dp)
            val bounds = node.getUnclippedBoundsInRoot()
            assertTrue("$desc should stay inside narrow selection dock", bounds.right <= selectionDockBounds.right + 1.dp)
        }
    }

    @Test
    @Config(sdk = [35], qualifiers = "w840dp-h400dp-xxhdpi")
    fun landscapeAndTabletLayoutUsesStartRailInNormalModeAndBottomSelectionDockWhenSelecting() {
        val clip = testClip("Landscape note", id = "land-1")
        val dropState = ClipDropState()
        var selectedTab by mutableStateOf(DockTab.CLIPS)

        compose.setContent {
            UniSyncTheme(themeMode = ThemeMode.DARK, accent = AccentName.INDIGO) {
                val widthDp = 840f
                val useRail = DockNavigationLogic.useNavigationRail(widthDp)
                val selecting = dropState.selectionArmed || dropState.selectionActive
                val bottomMode = resolveBottomDockMode(dropState.dragging, selecting, useRail)
                Scaffold(
                    modifier = Modifier.size(width = 840.dp, height = 380.dp),
                    bottomBar = {
                        if (bottomMode != BottomDockMode.NONE) {
                            Box(Modifier.fillMaxWidth(), contentAlignment = Alignment.Center) {
                                UniSyncBottomDock(
                                    mode = bottomMode,
                                    dockTab = selectedTab,
                                    onDockSelected = { selectedTab = it },
                                    onOpenShelf = {},
                                    shelfBadge = 0,
                                    selectedClips = listOf(clip).filter { it.id in dropState.selectedIds },
                                    peers = syntheticPeers(),
                                    dropTargets = emptyList(),
                                    dropState = dropState,
                                    onCopySelected = {},
                                    onShareSelected = {},
                                    onSetPinnedSelected = {},
                                    onDeleteSelected = {},
                                    onSendSelectedTo = {},
                                    onSendSelectedToTeam = {}
                                )
                            }
                        }
                    }
                ) { padding ->
                    Row(Modifier.fillMaxSize().padding(padding)) {
                        if (useRail) {
                            FloatingNavRail(
                                selected = selectedTab,
                                onSelect = { selectedTab = it },
                                onOpenShelf = {},
                                shelfBadge = 1,
                                modifier = Modifier.fillMaxHeight()
                            )
                        }
                        Box(Modifier.weight(1f).fillMaxHeight())
                    }
                }
            }
        }

        // Normal landscape/tablet mode: side rail is shown, bottom navigation dock is absent.
        compose.onNodeWithTag("floating-nav-rail").assertIsDisplayed()
        compose.onAllNodesWithText("Clips").assertCountEquals(1)
        compose.onNodeWithText("Codes").assertWidthIsAtLeast(48.dp).assertHeightIsAtLeast(48.dp).performClick()
        assertEquals(DockTab.CODES, selectedTab)
        compose.onNodeWithTag("floating-nav-dock").assertDoesNotExist()
        compose.onNodeWithTag("selection-action-dock").assertDoesNotExist()

        // Entering selection mode reveals the bottom SelectionActionDock even on wide screens.
        compose.runOnIdle {
            dropState.selectionArmed = true
            dropState.toggle(clip.id)
        }
        compose.waitForIdle()
        compose.onNodeWithTag("selection-action-dock").assertIsDisplayed()
        compose.onNodeWithContentDescription("Copy selected clips").assertIsEnabled()
    }

    @Test
    fun selectionModeMovesBulkActionsToBottomDockRemovesFabAndPreventsDuplicateRowControls() {
        val now = 1_700_000_000_000L
        val textClip = testClip("Quarterly roadmap draft", copiedMs = now, id = "clip-text")
        val urlClip = testClip("https://unisync.example/docs", copiedMs = now - 60_000L, id = "clip-url")
            .copy(primaryType = "Url", isPinned = true)
        val otpClip = testClip("Code 482 910", copiedMs = now - 10_000L, id = "clip-otp")
            .copy(
                otpInfo = OtpInfo("482 910", "482910", "GitHub", channel = OtpChannel.SMS, confidence = 99),
                smartLens = SmartLens.CODES
            )
        val items = listOf(textClip, urlClip, otpClip)
        val peers = syntheticPeers()
        val status = EngineStatus(
            deviceId = "self",
            deviceName = "This Phone",
            appVersion = "0.14.1",
            circleId = "circle-1",
            circleEpoch = 1L,
            quicAddr = "127.0.0.1:0",
            irohNodeId = null,
            peers = peers
        )
        val dropState = ClipDropState()
        val actions = syntheticActions()

        var topSyncClicks = 0
        var copiedIds: List<String> = emptyList()
        var sharedIds: List<String> = emptyList()
        var pinnedCall: Pair<List<String>, Boolean>? = null
        var deletedIds: List<String> = emptyList()
        var sentTarget: DropTarget? = null
        var sentToTeam = false

        compose.setContent {
            UniSyncTheme(themeMode = ThemeMode.LIGHT, accent = AccentName.INDIGO) {
                val selecting = dropState.selectionArmed || dropState.selectionActive
                val selectedClips = items.filter { it.id in dropState.selectedIds }
                val mode = resolveBottomDockMode(dropState.dragging, selecting, useRail = false)
                val dropTargets = remember(peers) {
                    peers.filterNot { it.isSelf }
                        .map { DropTarget(DropTargetKind.DEVICE, it.deviceName, deviceId = it.deviceId, online = it.connected) } +
                        DropTarget(DropTargetKind.PASTE_QUEUE, "Paste Queue")
                }

                Scaffold(
                    modifier = Modifier.size(width = 411.dp, height = 840.dp),
                    topBar = {
                        UniSyncTopBar(
                            chip = E2eeChipModel(E2eeState.ONLINE, "E2EE · 1 online", "Encrypted"),
                            scrolled = false,
                            onChipClick = {},
                            hideContent = {},
                            onCaptureNow = if (selecting) null else ({ topSyncClicks++ })
                        )
                    },
                    bottomBar = {
                        Box(Modifier.fillMaxWidth().padding(horizontal = 16.dp).dockClearance(), contentAlignment = Alignment.Center) {
                            UniSyncBottomDock(
                                mode = mode,
                                dockTab = DockTab.CLIPS,
                                onDockSelected = {},
                                onOpenShelf = {},
                                shelfBadge = 0,
                                selectedClips = selectedClips,
                                peers = peers,
                                dropTargets = dropTargets,
                                dropState = dropState,
                                onCopySelected = { copiedIds = selectedClips.map { it.id } },
                                onShareSelected = { sharedIds = selectedClips.map { it.id } },
                                onSetPinnedSelected = { pinned -> pinnedCall = selectedClips.map { it.id } to pinned },
                                onDeleteSelected = { deletedIds = selectedClips.map { it.id } },
                                onSendSelectedTo = { sentTarget = it },
                                onSendSelectedToTeam = { sentToTeam = true }
                            )
                        }
                    }
                ) { padding ->
                    ClipboardScreen(
                        items = items,
                        status = status,
                        query = "",
                        onQueryChange = {},
                        filter = ClipFilter.ALL,
                        onFilterChange = {},
                        selectedPeerId = null,
                        onPeerChange = {},
                        loading = false,
                        loadFailed = false,
                        hasMore = false,
                        onLoadMore = {},
                        pendingRemovalCount = 0,
                        pendingSecondsLeft = 0,
                        nowMs = now,
                        actions = actions,
                        onUndoRemovals = {},
                        onRequestDelete = {},
                        dropState = dropState,
                        modifier = Modifier.fillMaxSize().padding(padding)
                    )
                }
            }
        }

        // Normal mode: Sync clipboard is in the top bar (not an obscuring bottom FAB), and nav dock is shown.
        compose.onNodeWithContentDescription("Sync clipboard")
            .assertIsDisplayed()
            .assertWidthIsAtLeast(48.dp)
            .assertHeightIsAtLeast(48.dp)
            .performClick()
        assertEquals(1, topSyncClicks)
        compose.onAllNodesWithText("Sync clipboard").assertCountEquals(0)
        compose.onNodeWithTag("floating-nav-dock").assertIsDisplayed()
        compose.onNodeWithTag("selection-action-dock").assertDoesNotExist()
        // Normal mode row controls remain intact.
        compose.onNodeWithContentDescription("Open link in browser").assertIsDisplayed()

        // Enter selection mode via Select.
        compose.onNodeWithText("Select").assertHeightIsAtLeast(48.dp).performClick()
        compose.waitForIdle()

        // Nav dock is replaced by the floating bottom SelectionActionDock; top bar hides Sync clipboard.
        compose.onNodeWithTag("floating-nav-dock").assertDoesNotExist()
        compose.onNodeWithTag("selection-action-dock").assertIsDisplayed()
        compose.onAllNodesWithContentDescription("Sync clipboard").assertCountEquals(0)
        compose.onNodeWithText("Select clips").assertIsDisplayed()
        compose.onNodeWithText("Select all").assertIsDisplayed()
        compose.onNodeWithText("Done").assertIsDisplayed()
        compose.onAllNodesWithText("Clear").assertCountEquals(0)

        // Bulk actions appear ONLY once (in the bottom dock) and start disabled until a clip is chosen.
        compose.onAllNodesWithContentDescription("Copy selected clips").assertCountEquals(1)
        compose.onNodeWithContentDescription("Copy selected clips").assertIsNotEnabled()
        compose.onNodeWithContentDescription("Share selected clips").assertIsNotEnabled()
        compose.onNodeWithContentDescription("Pin selected clips").assertIsNotEnabled()
        compose.onNodeWithContentDescription("Delete selected clips").assertIsNotEnabled()
        compose.onNodeWithContentDescription("More for selected clips").assertIsNotEnabled()

        // Duplicate row controls are suppressed during selection mode so nothing intercepts selection.
        compose.onAllNodesWithContentDescription("Open link in browser").assertCountEquals(0)
        compose.onAllNodesWithContentDescription("Details").assertCountEquals(0)
        compose.onAllNodesWithContentDescription("Copy").assertCountEquals(0)
        compose.onAllNodesWithContentDescription("Share").assertCountEquals(0)

        // Toggle the pinned URL clip: checkbox turns ON, count updates, Pin button becomes Unpin.
        val urlNode = compose.onNodeWithContentDescription(urlClip.spokenSummary())
        urlNode.assertIsOff().performClick().assertIsOn()
        compose.onNodeWithText("1 selected").assertIsDisplayed()
        compose.onNodeWithContentDescription("Unpin selected clips").assertIsEnabled().performClick()
        assertEquals(listOf("clip-url") to false, pinnedCall)

        // Select All picks both non-OTP clips (excludes OTP), swaps Select all -> Clear.
        compose.onNodeWithText("Select all").performClick()
        compose.onNodeWithText("2 selected").assertIsDisplayed()
        compose.onNodeWithText("Clear").assertIsDisplayed()
        compose.onAllNodesWithText("Select all").assertCountEquals(0)
        assertFalse("OTP must not be selected by Select All", otpClip.id in dropState.selectedIds)

        // Trigger Copy, Share, Delete, and More menu actions from the bottom dock.
        compose.onNodeWithContentDescription("Copy selected clips").assertIsEnabled().performClick()
        assertEquals(setOf("clip-text", "clip-url"), copiedIds.toSet())

        // Tapping the OTP card during selection mode does not trigger OTP actions or add it to selection.
        compose.onNodeWithContentDescription("Verification code, not included in bulk selection")
            .assertIsDisplayed()
            .performClick()
        assertFalse("OTP stays excluded after tap during selection", otpClip.id in dropState.selectedIds)

        compose.onNodeWithContentDescription("Share selected clips").assertIsEnabled().performClick()
        assertEquals(setOf("clip-text", "clip-url"), sharedIds.toSet())

        compose.onNodeWithContentDescription("More for selected clips").assertIsEnabled().performClick()
        compose.onNodeWithText("Send to Offline PC · Offline").assertIsNotEnabled()
        compose.onNodeWithText("Send to Mac Studio").assertIsEnabled().performClick()
        assertEquals("mac", sentTarget?.deviceId)

        compose.onNodeWithContentDescription("More for selected clips").performClick()
        compose.onNodeWithText("Send to Team").assertIsEnabled().performClick()
        assertTrue(sentToTeam)

        compose.onNodeWithContentDescription("Delete selected clips").assertIsEnabled().performClick()
        assertEquals(setOf("clip-text", "clip-url"), deletedIds.toSet())

        // Dragging morphs bottom dock into DropTargetsDock, then ending drag restores SelectionActionDock.
        compose.runOnIdle { assertTrue(dropState.beginDrag()) }
        compose.waitForIdle()
        compose.onNodeWithTag("drop-targets-dock").assertIsDisplayed()
        compose.onNodeWithTag("selection-action-dock").assertDoesNotExist()
        compose.runOnIdle { dropState.endDrag() }
        compose.waitForIdle()
        compose.onNodeWithTag("selection-action-dock").assertIsDisplayed()

        // Clear resets selection to 0 while keeping selection mode open; Done exits back to FloatingDock.
        compose.onNodeWithText("Clear").performClick()
        compose.onNodeWithText("Select clips").assertIsDisplayed()
        compose.onNodeWithTag("selection-action-dock").assertIsDisplayed()
        compose.onNodeWithText("Done").performClick()
        compose.onNodeWithTag("floating-nav-dock").assertIsDisplayed()
        compose.onNodeWithTag("selection-action-dock").assertDoesNotExist()
    }

    @Test
    fun copyButtonDisablesWhenSelectionMixesAttachmentsAndText() {
        val textClip = testClip("plain note", id = "t1")
        val fileClip = testClip("deck.pdf", id = "f1").copy(primaryType = "File", fileName = "deck.pdf")
        var selected by mutableStateOf(listOf(fileClip))

        compose.setContent {
            UniSyncTheme(themeMode = ThemeMode.DARK, accent = AccentName.EMERALD) {
                Box(Modifier.width(379.dp)) {
                    SelectionActionDock(
                        clips = selected,
                        peers = emptyList(),
                        onCopy = {},
                        onShare = {},
                        onSetPinned = {},
                        onDelete = {},
                        onSendTo = {},
                        onSendToTeam = {}
                    )
                }
            }
        }

        // Single attachment can be copied by itself.
        compose.onNodeWithContentDescription("Copy selected clips").assertIsEnabled()

        // Mixing attachment + text disables Copy while keeping Share/Pin/Delete/More enabled.
        selected = listOf(fileClip, textClip)
        compose.waitForIdle()
        compose.onNodeWithContentDescription("Copy selected clips").assertIsNotEnabled()
        compose.onNodeWithContentDescription("Share selected clips").assertIsEnabled()
        compose.onNodeWithContentDescription("Pin selected clips").assertIsEnabled()
        compose.onNodeWithContentDescription("Delete selected clips").assertIsEnabled()
        compose.onNodeWithContentDescription("More for selected clips").assertIsEnabled()
    }

    @Test
    fun backPressExitsSelectionModeWithoutClearingFiltersAndRespectsBottomGestureInsets() {
        val dropState = ClipDropState().apply {
            selectionArmed = true
            toggle("clip-1")
        }
        var activeQuery by mutableStateOf("invoice")
        var backDispatcher: androidx.activity.OnBackPressedDispatcher? = null

        compose.setContent {
            backDispatcher = LocalOnBackPressedDispatcherOwner.current?.onBackPressedDispatcher
            val selecting = dropState.selectionArmed || dropState.selectionActive
            androidx.activity.compose.BackHandler(enabled = selecting || activeQuery.isNotEmpty()) {
                if (selecting) dropState.clear()
                else activeQuery = ""
            }
            UniSyncTheme(themeMode = ThemeMode.LIGHT, accent = AccentName.INDIGO) {
                Box(
                    modifier = Modifier
                        .size(width = 360.dp, height = 640.dp),
                    contentAlignment = Alignment.BottomCenter
                ) {
                    Box(
                        modifier = Modifier
                            .fillMaxWidth()
                            .windowInsetsPadding(WindowInsets(bottom = 32.dp))
                            .padding(horizontal = 16.dp).dockClearance(),
                        contentAlignment = Alignment.Center
                    ) {
                        UniSyncBottomDock(
                            mode = resolveBottomDockMode(dropState.dragging, selecting, useRail = false),
                            dockTab = DockTab.CLIPS,
                            onDockSelected = {},
                            onOpenShelf = {},
                            shelfBadge = 0,
                            selectedClips = listOf(testClip("Invoice #42", id = "clip-1")),
                            peers = emptyList(),
                            dropTargets = emptyList(),
                            dropState = dropState,
                            onCopySelected = {},
                            onShareSelected = {},
                            onSetPinnedSelected = {},
                            onDeleteSelected = {},
                            onSendSelectedTo = {},
                            onSendSelectedToTeam = {}
                        )
                    }
                }
            }
        }

        val dockBounds = compose.onNodeWithTag("selection-action-dock").assertIsDisplayed().getUnclippedBoundsInRoot()
        assertTrue(
            "Floating dock bottom (${dockBounds.bottom}) must stay clear of 32 dp bottom gesture inset + 4 dp padding",
            dockBounds.bottom <= 640.dp - 36.dp
        )

        // First back press exits selection mode while preserving search query.
        compose.runOnIdle { backDispatcher?.onBackPressed() }
        compose.waitForIdle()
        assertFalse(dropState.selectionActive)
        assertFalse(dropState.selectionArmed)
        assertEquals("invoice", activeQuery)
        compose.onNodeWithTag("floating-nav-dock").assertIsDisplayed()

        // Second back press clears the search query.
        compose.runOnIdle { backDispatcher?.onBackPressed() }
        compose.waitForIdle()
        assertEquals("", activeQuery)
    }

    @Test
    fun normalModeBackCollapsesExpandedClipAndEmptyFeedOffersNonObscuringSyncClipboard() {
        val now = 1_700_000_000_000L
        val listState = LazyListState()
        var items by mutableStateOf(listOf(testClip("Expandable synthesis note", copiedMs = now, id = "exp-1")))
        val actions = syntheticActions()
        var backDispatcher: androidx.activity.OnBackPressedDispatcher? = null

        compose.setContent {
            backDispatcher = LocalOnBackPressedDispatcherOwner.current?.onBackPressedDispatcher
            UniSyncTheme(themeMode = ThemeMode.DARK, accent = AccentName.INDIGO) {
                Box(Modifier.size(width = 360.dp, height = 640.dp)) {
                    ClipboardScreen(
                        items = items,
                        status = null,
                        query = "",
                        onQueryChange = {},
                        filter = ClipFilter.ALL,
                        onFilterChange = {},
                        selectedPeerId = null,
                        onPeerChange = {},
                        loading = false,
                        loadFailed = false,
                        hasMore = false,
                        onLoadMore = {},
                        pendingRemovalCount = 0,
                        pendingSecondsLeft = 0,
                        nowMs = now,
                        actions = actions,
                        onUndoRemovals = {},
                        onRequestDelete = {},
                        listState = listState,
                        modifier = Modifier.fillMaxSize()
                    )
                }
            }
        }

        // Expand the card inline, then press Back to collapse it.
        compose.onNodeWithText("Expandable synthesis note").performClick()
        compose.onNodeWithText("Copy").assertIsDisplayed()
        compose.onNodeWithText("Delete").assertDoesNotExist()
        compose.onNodeWithContentDescription("Details").assertIsDisplayed()
        compose.runOnIdle { backDispatcher?.onBackPressed() }
        compose.waitForIdle()
        compose.onAllNodesWithText("Copy").assertCountEquals(0)

        // Undo can add a section above Today. Only readers at the top should see the new first row.
        val today = List(15) { testClip("Note $it", now, "note-$it") }
        val pinned = testClip("Restored clip", now, "pin").copy(isPinned = true)
        compose.runOnIdle { items = today }
        compose.runOnIdle { items = listOf(pinned) + today }
        compose.onNodeWithText("Restored clip").assertIsDisplayed()
        compose.runOnIdle { items = today }
        compose.runOnIdle { listState.requestScrollToItem(5) }
        fun readingPosition() = listState.layoutInfo.visibleItemsInfo
            .first { it.index == listState.firstVisibleItemIndex }.let { it.key to it.offset }
        val before = compose.runOnIdle { readingPosition() }
        assertEquals("note-4", before.first)
        compose.runOnIdle { items = listOf(pinned) + today }
        compose.runOnIdle { assertEquals(before, readingPosition()) }

        // When empty, EmptyFeed surfaces Sync clipboard inline (48 dp target) and hides dead-end Select.
        items = emptyList()
        compose.waitForIdle()
        compose.onAllNodesWithText("Select").assertCountEquals(0)
        compose.onNodeWithText("Sync clipboard")
            .assertIsDisplayed()
            .assertHeightIsAtLeast(48.dp)
    }
}
