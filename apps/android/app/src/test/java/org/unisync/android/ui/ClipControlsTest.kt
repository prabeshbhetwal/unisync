package org.unisync.android.ui

import android.net.Uri
import android.os.Looper
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.IntrinsicSize
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.width
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.test.performScrollToIndex
import androidx.compose.ui.test.onNodeWithTag
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.test.SemanticsMatcher
import androidx.compose.ui.test.assert
import androidx.compose.ui.test.assertCountEquals
import androidx.compose.ui.test.assertHasClickAction
import androidx.compose.ui.test.assertHeightIsAtLeast
import androidx.compose.ui.test.assertIsDisplayed
import androidx.compose.ui.test.assertIsEnabled
import androidx.compose.ui.test.assertIsNotEnabled
import androidx.compose.ui.test.assertIsOff
import androidx.compose.ui.test.assertIsOn
import androidx.compose.ui.test.getUnclippedBoundsInRoot
import androidx.compose.ui.test.hasClickAction
import androidx.compose.ui.test.junit4.createComposeRule
import androidx.compose.ui.test.onAllNodesWithText
import androidx.compose.ui.test.onNodeWithContentDescription
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import androidx.compose.ui.unit.Density
import androidx.compose.ui.unit.dp
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import org.unisync.android.finishTestTransfers
import org.unisync.android.nativebridge.PasteItem
import org.unisync.android.nativebridge.PeerInfo
import org.unisync.android.testFileOffer
import org.unisync.android.ui.components.ClipActionGroup
import org.unisync.android.ui.components.ClipActionRow
import org.unisync.android.ui.components.ClipTool
import org.unisync.android.ui.components.DetailImagePreview
import org.unisync.android.ui.components.UniSyncFilterChips
import org.unisync.android.ui.components.UniSyncIcons
import org.unisync.android.ui.screens.InAppShare
import org.unisync.android.ui.screens.ShareBottomSheet
import org.unisync.android.ui.screens.ShareFileTransport
import org.unisync.android.ui.screens.ShareSheetRepository
import org.unisync.android.ui.screens.WorkspaceTransport
import org.unisync.android.ui.screens.buildSections
import org.unisync.android.ui.state.ClipFilter
import org.unisync.android.ui.state.ClipImagePreview
import org.unisync.android.ui.theme.AccentName
import org.unisync.android.ui.theme.ThemeMode
import org.unisync.android.ui.theme.UniSyncTheme
import java.io.File
import java.util.concurrent.CopyOnWriteArrayList

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [35], qualifiers = "w411dp-h840dp-xxhdpi")
class ClipControlsTest {
    @get:Rule val compose = createComposeRule()

    private val image = PasteItem(
        "image", "phone", "Phone", 1_800_000_000_000L, "Image", "lake.png", null,
        false, null, false, emptyList(), 2048, "lake.png", true
    )

    @Test
    fun filterPillsScrollAndKeepThePinnedToggleIndependent() {
        var selected by mutableStateOf(ClipFilter.ALL)
        var pinned by mutableStateOf(false)
        compose.setContent {
            UniSyncTheme(themeMode = ThemeMode.DARK, accent = AccentName.INDIGO) {
                UniSyncFilterChips(
                    ClipFilter.contentFilters, selected, { it.label }, { selected = it },
                    Modifier.width(411.dp).testTag("filters"), pinned = pinned, onTogglePinned = { pinned = !pinned }
                )
            }
        }
        for (name in listOf("All", "Codes", "Text")) {
            val chip = compose.onNodeWithText(name).assertIsDisplayed().assertHasClickAction()
            assertTrue("$name should fit on screen", chip.getUnclippedBoundsInRoot().right <= 411.dp)
        }
        compose.onNodeWithText("More").assertDoesNotExist()

        val filters = compose.onNodeWithTag("filters")
        filters.performScrollToIndex(ClipFilter.contentFilters.size)
        compose.onNodeWithText("Pinned").performClick()
        filters.performScrollToIndex(ClipFilter.contentFilters.indexOf(ClipFilter.IMAGES))
        compose.onNodeWithText("Images").performClick()
        compose.runOnIdle {
            assertEquals(ClipFilter.IMAGES, selected)
            assertTrue(pinned)
        }

        filters.performScrollToIndex(0)
        compose.onNodeWithText("All").performClick()
        compose.runOnIdle {
            assertEquals(ClipFilter.ALL, selected)
            assertTrue(pinned)
        }
    }

    @Test
    @GraphicsMode(GraphicsMode.Mode.NATIVE)
    fun zoomIsASingleFullPreviewActionOnlyWhenThereArePixels() {
        var opens = 0
        var preview by mutableStateOf(ClipImagePreview(loading = true))
        compose.setContent {
            UniSyncTheme(themeMode = ThemeMode.LIGHT, accent = AccentName.INDIGO) {
                DetailImagePreview(image, preview) { opens++ }
            }
        }
        compose.onAllNodes(hasClickAction()).assertCountEquals(0)
        compose.runOnIdle { preview = ClipImagePreview() }
        compose.onAllNodes(hasClickAction()).assertCountEquals(0)
        compose.runOnIdle { preview = ClipImagePreview(ImageBitmap(8, 24)) }
        compose.onAllNodes(hasClickAction()).assertCountEquals(1)
        val button = compose.onNodeWithContentDescription("lake.png").assertHeightIsAtLeast(180.dp)
            .assert(SemanticsMatcher.expectValue(SemanticsProperties.Role, Role.Button))
        assertEquals("Zoom image", button.fetchSemanticsNode().config[SemanticsActions.OnClick].label)
        button.performClick()
        assertEquals(1, opens)
        compose.onAllNodesWithText("Zoom").assertCountEquals(0)
    }

    @Test
    fun largeTextToolsAndRowsExposeOneButtonPerAction() {
        val actions = mutableListOf<String>()
        compose.setContent {
            UniSyncTheme(themeMode = ThemeMode.DARK, accent = AccentName.INDIGO) {
                CompositionLocalProvider(LocalDensity provides Density(LocalDensity.current.density, 2f)) {
                    Column(Modifier.width(296.dp)) {
                        Row(Modifier.height(IntrinsicSize.Min)) {
                            ClipTool("Share", UniSyncIcons.Share) { actions += "Share" }
                            ClipTool("Open", UniSyncIcons.Open) { actions += "Open" }
                            ClipTool("Save as", UniSyncIcons.Save) { actions += "Save as" }
                        }
                        ClipActionGroup {
                            ClipActionRow("Move to Work", UniSyncIcons.Next) { actions += "Move to Work" }
                            ClipActionRow("Download now", UniSyncIcons.Lazy, enabled = false) {}
                        }
                    }
                }
            }
        }
        val expected = listOf("Share", "Open", "Save as", "Move to Work")
        val heights = expected.take(3).map {
            val bounds = compose.onNodeWithText(it).getUnclippedBoundsInRoot()
            bounds.bottom - bounds.top
        }
        assertEquals(1, heights.distinct().size)
        expected.forEach { label ->
            compose.onNodeWithText(label).assertIsDisplayed().assertHeightIsAtLeast(48.dp)
                .assert(SemanticsMatcher.expectValue(SemanticsProperties.Role, Role.Button)).performClick()
        }
        compose.onNodeWithText("Download now").assertIsNotEnabled()
        assertEquals(expected, actions)
    }

    @Test
    @GraphicsMode(GraphicsMode.Mode.NATIVE)
    fun imageShareOnlyOffersTheOriginalToTheSelectedDeviceAfterRediscovery() {
        val context = RuntimeEnvironment.getApplication()
        val mac = PeerInfo("mac", "Studio Mac", "macos", false, true, null)
        val pc = PeerInfo("pc", "Desktop", "windows", false, true, null)
        val self = PeerInfo("phone", "This phone", "android", true, true, null)
        var peers by mutableStateOf(listOf(self, mac, pc))
        val original = File(context.filesDir, "lake.png").apply { writeText("complete original") }
        val offers = CopyOnWriteArrayList<Pair<String, String>>()
        val share = InAppShare(ShareSheetRepository(
            WorkspaceTransport { operation, _ -> check(operation == "share.metadata"); JSONObject() },
            ShareFileTransport(
                paired = { listOf(mac, pc) },
                originals = { _, _ -> listOf(Uri.fromFile(original)) },
                visible = { true },
                send = { peer, paths, _, ids ->
                    check(ids == listOf(image.id))
                    offers.add(peer to File(paths.single()).readText())
                    testFileOffer(peer)
                },
                awaitEngine = { true }
            )
        ))
        try {
            share.open(listOf(image))
            compose.setContent {
                UniSyncTheme(themeMode = ThemeMode.DARK, accent = AccentName.INDIGO) {
                    share.batch?.let { batch ->
                        ShareBottomSheet(
                            title = "lake.png", preview = "", batch = batch, peers = peers,
                            repository = share.repository, onDone = {}, onDismiss = share::close,
                            retained = share.draft, onPairDevice = {}
                        )
                    }
                }
            }
            compose.onNodeWithText("This phone").assertDoesNotExist()
            compose.onNodeWithText("Send").assertIsNotEnabled()
            compose.onNodeWithText("Studio Mac").assertIsDisplayed().assertIsOff().performClick()
            compose.onNodeWithText("Studio Mac").assertIsOn()
            compose.onNodeWithText("Send to 1 device").assertExists()
            compose.runOnIdle { peers = listOf(pc, mac, self, mac) }
            compose.mainClock.advanceTimeByFrame()
            compose.onNodeWithText("Studio Mac").assertIsOn()
            compose.onNodeWithText("Desktop").assertIsOff()
            compose.runOnIdle { peers = listOf(pc, self) }
            compose.mainClock.advanceTimeByFrame()
            compose.onNodeWithText("Desktop").assertIsOff()
            compose.onNodeWithText("Send").assertIsNotEnabled()
            compose.runOnIdle { peers = listOf(self, pc, mac) }
            compose.mainClock.advanceTimeByFrame()
            compose.onNodeWithText("Studio Mac").assertIsOn()
            val draft = checkNotNull(share.draft)
            compose.onNodeWithText("Send to 1 device").assertIsDisplayed().assertIsEnabled().performClick()
            compose.runOnIdle {
                assertTrue("No send started", draft.state.busy || draft.state.error != null || share.finished != null)
            }
            // The retained ViewModel receives the IO result on Android's main looper.
            compose.waitUntil(10_000) {
                shadowOf(Looper.getMainLooper()).idle()
                !draft.state.busy
            }
            assertTrue(draft.state.error ?: "The sheet did not finish", share.finished != null)
            assertEquals(listOf("mac" to "complete original"), offers.toList())
        } finally {
            share.close()
            finishTestTransfers(context)
        }
    }

    @Test
    fun metadataChangesAndUndoKeepAnOlderClipOutOfTodayUntilCopied() {
        val now = image.updatedMs
        val old = image.copy(copiedMs = now - 3 * 86_400_000L)
        fun title(clip: PasteItem) = buildSections(listOf(clip), now).single().title
        assertEquals("Pinned", title(old.copy(isPinned = true)))
        assertEquals("Earlier", title(old.copy(isPinned = false, updatedMs = now)))
        assertEquals("Today", title(old.copy(copiedMs = now)))
    }
}
