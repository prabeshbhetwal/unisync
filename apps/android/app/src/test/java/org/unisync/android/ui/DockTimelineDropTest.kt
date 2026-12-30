package org.unisync.android.ui

import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.unit.dp
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.unisync.android.nativebridge.PeerInfo
import org.unisync.android.testClip
import org.unisync.android.ui.components.DockNavigationLogic
import org.unisync.android.ui.components.DockTab
import org.unisync.android.ui.components.EdgeTimelineLogic
import org.unisync.android.ui.screens.SelectionDockLogic
import org.unisync.android.ui.state.ClipDropLogic
import org.unisync.android.ui.state.ClipDropState
import org.unisync.android.ui.state.ClipFilter
import org.unisync.android.ui.state.DropTarget
import org.unisync.android.ui.state.DropTargetKind

/**
 * PRO-86 Wave 2 — floating dock navigation state, scroll-only edge timeline math, and
 * drag-to-drop selection rules.
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class DockTimelineDropTest {

    // ── Floating dock navigation ─────────────────────────────────────────

    @Test
    fun `dock holds exactly the four primary destinations in order`() {
        assertEquals(
            listOf(DockTab.CLIPS, DockTab.CODES, DockTab.TRANSFERS, DockTab.SETTINGS),
            DockNavigationLogic.orderedTabs
        )
        assertEquals(listOf("Clips", "Codes", "Transfers", "Settings"), DockNavigationLogic.orderedTabs.map { it.label })
    }

    @Test
    fun `screens map onto dock tabs and junk-drawer pages highlight nothing`() {
        assertEquals(DockTab.CLIPS, dockTabFor(AppTab.CLIPBOARD, ClipFilter.ALL))
        assertEquals(DockTab.CLIPS, dockTabFor(AppTab.CLIPBOARD, ClipFilter.PINNED))
        assertEquals(DockTab.CODES, dockTabFor(AppTab.CLIPBOARD, ClipFilter.CODES))
        assertEquals(DockTab.TRANSFERS, dockTabFor(AppTab.SEND, ClipFilter.ALL))
        assertEquals(DockTab.SETTINGS, dockTabFor(AppTab.SETTINGS, ClipFilter.ALL))
        assertEquals(DockTab.SETTINGS, dockTabFor(AppTab.CAPTURE, ClipFilter.ALL))
        // Circle and the removed Teams tab are reachable from the Quick Shelf only.
        assertNull(dockTabFor(AppTab.CIRCLE, ClipFilter.ALL))
        assertNull(dockTabFor(AppTab.TEAMS, ClipFilter.ALL))
    }

    @Test
    fun `dock labels shrink only when a narrow phone cannot fit them`() {
        val doubleText = listOf(52f, 64f, 100f, 86f, 56f)
        fun width(scale: Float) = 16f + doubleText.sumOf { maxOf(48f, it * scale + 2f).toDouble() }

        assertEquals(1f, DockNavigationLogic.labelScale(doubleText, 2f, 16f, 411f - 16f), 0f)
        val narrow = DockNavigationLogic.labelScale(doubleText, 2f, 16f, 360f - 16f)
        assertTrue(width(narrow) <= 360 - 16)
        // 12 sp doubled is 24, so the labels stay well above normal size.
        assertTrue(narrow >= 0.8f)
    }

    @Test
    fun `reselecting the active tab is detected for scroll-to-top`() {
        assertTrue(DockNavigationLogic.isReselect(DockTab.CLIPS, DockTab.CLIPS))
        assertFalse(DockNavigationLogic.isReselect(DockTab.CLIPS, DockTab.CODES))
    }

    @Test
    fun `dock uses distinct filled and outlined icons for every tab`() {
        DockNavigationLogic.orderedTabs.forEach { tab ->
            assertTrue(
                "${tab.label} should use distinct selected/unselected icons",
                tab.selectedIcon != tab.unselectedIcon
            )
        }
    }

    @Test
    fun `navigation switches to side rail on landscape and tablets while bottom dock adapts to mode`() {
        assertFalse(DockNavigationLogic.useNavigationRail(360f))
        assertFalse(DockNavigationLogic.useNavigationRail(599f))
        assertTrue(DockNavigationLogic.useNavigationRail(600f))
        assertTrue(DockNavigationLogic.useNavigationRail(840f))

        assertEquals(BottomDockMode.NAVIGATION, resolveBottomDockMode(dragging = false, selecting = false, useRail = false))
        assertEquals(BottomDockMode.NONE, resolveBottomDockMode(dragging = false, selecting = false, useRail = true))
        assertEquals(BottomDockMode.SELECTION, resolveBottomDockMode(dragging = false, selecting = true, useRail = false))
        assertEquals(BottomDockMode.SELECTION, resolveBottomDockMode(dragging = false, selecting = true, useRail = true))
        assertEquals(BottomDockMode.DROP_TARGETS, resolveBottomDockMode(dragging = true, selecting = true, useRail = false))
        assertEquals(BottomDockMode.DROP_TARGETS, resolveBottomDockMode(dragging = true, selecting = true, useRail = true))
    }

    @Test
    fun `equal slots apply when labels fit cleanly and horizontal scroll guards extreme narrow widths`() {
        val normalWidths = listOf(28f, 35f, 54f, 46f, 30f)
        assertTrue(DockNavigationLogic.useEqualSlotWeights(normalWidths, 12f, 37f, 379f))
        assertFalse(DockNavigationLogic.needsHorizontalScroll(normalWidths, 1f, 8f, 20f, 296f))

        val hugeWidths = listOf(110f, 120f, 160f, 140f, 110f)
        assertFalse(DockNavigationLogic.useEqualSlotWeights(hugeWidths, 4f, 20f, 240f))
        val minScale = DockNavigationLogic.labelScale(hugeWidths, 4f, 20f, 240f)
        assertTrue(DockNavigationLogic.needsHorizontalScroll(hugeWidths, minScale, 4f, 20f, 240f))
        assertEquals("7", DockNavigationLogic.badgeText(7))
        assertEquals("99", DockNavigationLogic.badgeText(99))
        assertEquals("99+", DockNavigationLogic.badgeText(142))
    }

    @Test
    fun `selection dock helpers keep Clear distinct from Done and build overflow targets`() {
        val a = testClip("first", id = "a").copy(isPinned = false)
        val b = testClip("second", id = "b").copy(isPinned = true)

        assertEquals("Select clips", SelectionDockLogic.selectionSummary(0, 0))
        assertEquals("2 selected", SelectionDockLogic.selectionSummary(2, 2))
        assertEquals("1 selected · 2 hidden", SelectionDockLogic.selectionSummary(1, 3))

        assertFalse(SelectionDockLogic.showClearAction(visibleSelected = 0, totalSelected = 0, selectableCount = 3))
        assertFalse(SelectionDockLogic.showClearAction(visibleSelected = 1, totalSelected = 1, selectableCount = 3))
        assertTrue(SelectionDockLogic.showClearAction(visibleSelected = 3, totalSelected = 3, selectableCount = 3))
        assertTrue(SelectionDockLogic.showClearAction(visibleSelected = 0, totalSelected = 2, selectableCount = 3))

        assertEquals("Pin", SelectionDockLogic.pinActionLabel(listOf(a, b)))
        assertEquals("Unpin", SelectionDockLogic.pinActionLabel(listOf(b)))
        assertEquals("Pin selected clips", SelectionDockLogic.pinContentDescription(listOf(a)))
        assertEquals("Unpin selected clips", SelectionDockLogic.pinContentDescription(listOf(b)))

        val peers = listOf(
            PeerInfo("self", "This Phone", "android", isSelf = true, connected = true, transportTier = "local"),
            PeerInfo("mac", "Mac Studio", "macos", isSelf = false, connected = true, transportTier = "lan"),
            PeerInfo("pc", "Office PC", "windows", isSelf = false, connected = false, transportTier = null)
        )
        val targets = SelectionDockLogic.buildMoreTargets(peers)
        assertEquals(listOf("Mac Studio", "Office PC", "Paste Queue"), targets.map { it.label })
        assertEquals(listOf(true, false, true), targets.map { ClipDropLogic.acceptsDrop(it) })
    }

    // ── Edge timeline ────────────────────────────────────────────────────

    @Test
    fun `timeline is needed only when the list overflows the viewport`() {
        assertTrue(EdgeTimelineLogic.needed(visibleItems = 10, totalItems = 11))
        assertFalse(EdgeTimelineLogic.needed(visibleItems = 10, totalItems = 10))
        assertFalse(EdgeTimelineLogic.needed(visibleItems = 10, totalItems = 0))
        assertFalse(EdgeTimelineLogic.needed(visibleItems = 0, totalItems = 0))
    }

    @Test
    fun `idle first frame stays hidden and only the delayed signal starts fading`() {
        assertEquals(1_000L, EdgeTimelineLogic.FADE_DELAY_MS)
        assertEquals(0f, EdgeTimelineLogic.targetAlpha(false, false, false), 0f)
        assertEquals(1f, EdgeTimelineLogic.targetAlpha(true, false, false), 0f)
        assertEquals(1f, EdgeTimelineLogic.targetAlpha(false, true, false), 0f)
        assertEquals(0f, EdgeTimelineLogic.targetAlpha(false, true, true), 0f)
        assertEquals(1f, EdgeTimelineLogic.targetAlpha(true, true, true), 0f)
    }

    @Test
    fun `thumb stays inside the padded track even at the very bottom`() {
        val (height, top) = EdgeTimelineLogic.thumbBounds(100.dp, 0.25f, 1.5f)
        assertEquals(25.dp, height)
        assertEquals(100.dp, top + height)
        assertEquals(0.dp to 0.dp, EdgeTimelineLogic.thumbBounds(0.dp, 0.1f, 1f))
    }

    @Test
    fun `thumb fraction clamps tiny and single-screen lists`() {
        assertEquals(1f, EdgeTimelineLogic.thumbFraction(visibleItems = 10, totalItems = 10), 0f)
        assertEquals(0.5f, EdgeTimelineLogic.thumbFraction(visibleItems = 5, totalItems = 10), 0.001f)
        assertEquals(0.08f, EdgeTimelineLogic.thumbFraction(visibleItems = 1, totalItems = 1000), 0.001f)
        assertEquals(1f, EdgeTimelineLogic.thumbFraction(visibleItems = 0, totalItems = 0), 0f)
    }

    @Test
    fun `thumb offset spans the free track from top to bottom`() {
        assertEquals(0f, EdgeTimelineLogic.offsetFraction(0, 10, 30), 0f)
        assertEquals(0.5f, EdgeTimelineLogic.offsetFraction(10, 10, 30), 0.001f)
        assertEquals(1f, EdgeTimelineLogic.offsetFraction(20, 10, 30), 0f)
        assertEquals(0f, EdgeTimelineLogic.offsetFraction(0, 30, 30), 0f) // single screen
    }

    // ── Drag-to-drop selection ───────────────────────────────────────────

    @Test
    fun `drag requires a live selection and the dock stays calm otherwise`() {
        assertFalse(ClipDropLogic.canDrag(emptySet()))
        assertTrue(ClipDropLogic.canDrag(setOf("clip-1")))
    }

    @Test
    fun `device drops ask for confirmation but the paste queue accepts directly`() {
        val device = DropTarget(DropTargetKind.DEVICE, "Studio Mac", deviceId = "dev-1", online = true)
        val queue = DropTarget(DropTargetKind.PASTE_QUEUE, "Paste Queue")
        assertTrue(ClipDropLogic.requiresConfirmation(device))
        assertFalse(ClipDropLogic.requiresConfirmation(queue))
        assertTrue(ClipDropLogic.acceptsDrop(device))
        assertTrue(ClipDropLogic.acceptsDrop(queue))
        assertFalse(ClipDropLogic.acceptsDrop(device.copy(online = false)))
    }

    @Test
    fun `cancelling a device confirmation preserves the selection`() {
        val state = ClipDropState()
        state.toggle("clip-1")
        state.toggle("clip-2")
        assertTrue(state.selectionActive)
        assertTrue(state.beginDrag())
        state.requestSendToDevice(DropTarget(DropTargetKind.DEVICE, "Studio Mac", deviceId = "dev-1"))
        assertEquals("dev-1", state.pendingConfirm?.deviceId)
        state.cancelConfirm()
        assertNull(state.pendingConfirm)
        assertEquals(setOf("clip-1", "clip-2"), state.selectedIds) // selection preserved
        state.endDrag()
        assertFalse(state.dragging)
    }

    @Test
    fun `offline device drops never open the confirmation`() {
        val state = ClipDropState()
        state.toggle("clip-1")
        state.requestSendToDevice(DropTarget(DropTargetKind.DEVICE, "Offline PC", deviceId = "dev-9", online = false))
        assertNull(state.pendingConfirm)
    }

    @Test
    fun `confirmed send completes the session and clears the selection`() {
        val state = ClipDropState()
        state.selectionArmed = true
        state.selectAll(listOf("clip-1", "clip-2"))
        state.requestSendToDevice(DropTarget(DropTargetKind.DEVICE, "Studio Mac", deviceId = "dev-1"))
        val sent = state.confirmSend()
        assertEquals("dev-1", sent?.deviceId)
        assertTrue(state.selectedIds.isEmpty())
        assertFalse(state.selectionArmed)
        assertNull(state.pendingConfirm)
    }

    @Test
    fun `select all and clear manage the selection set`() {
        val state = ClipDropState()
        state.selectAll(listOf("a", "b", "c"))
        assertEquals(setOf("a", "b", "c"), state.selectedIds)
        state.toggle("b")
        assertEquals(setOf("a", "c"), state.selectedIds)
        state.clearSelection()
        assertFalse(state.selectionActive)
        assertTrue(state.selectionArmed)
        state.clear()
        assertFalse(state.selectionActive)
        assertFalse(state.selectionArmed)
        assertFalse(state.beginDrag()) // empty selection cannot start a drag
    }

    @Test
    fun `drag hit testing follows scrolling targets and cancellation preserves selection`() {
        val state = ClipDropState()
        state.toggle("clip")
        assertFalse(state.dragging)
        val queue = DropTarget(DropTargetKind.PASTE_QUEUE, "Queue")
        val bounds = Rect(10f, 20f, 50f, 70f)
        assertTrue(state.beginDrag())
        state.register(queue, bounds)
        assertNull(state.hovered)
        state.moveDrag(Offset(30f, 35f))
        assertEquals(queue, state.hovered)
        state.register(queue, Rect.Zero)
        assertNull(state.hovered)
        state.register(DropTarget(DropTargetKind.DEVICE, "PC", "d", false), bounds)
        assertNull(state.hovered)
        state.endDrag()
        assertFalse(state.dragging)
        assertEquals(setOf("clip"), state.selectedIds)
    }
}
