package org.unisync.android.ui

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.unisync.android.ui.components.DockNavigationLogic
import org.unisync.android.ui.components.DockTab
import org.unisync.android.ui.components.EdgeTimelineLogic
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
    fun `reselecting the active tab is detected for scroll-to-top`() {
        assertTrue(DockNavigationLogic.isReselect(DockTab.CLIPS, DockTab.CLIPS))
        assertFalse(DockNavigationLogic.isReselect(DockTab.CLIPS, DockTab.CODES))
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
    fun `timeline is fully visible while scrolling and fades about one second after the stop`() {
        val stopMs = 1_000_000L
        assertEquals(1f, EdgeTimelineLogic.alpha(isScrolling = true, lastScrollStopMs = 0L, nowMs = stopMs), 0f)
        assertEquals(
            1f,
            EdgeTimelineLogic.alpha(false, stopMs, stopMs + EdgeTimelineLogic.FADE_DELAY_MS - 1),
            0f
        )
        assertEquals(0f, EdgeTimelineLogic.alpha(false, stopMs, stopMs + EdgeTimelineLogic.FADE_DELAY_MS), 0f)
        // Composed away once the fade animation has finished.
        assertTrue(EdgeTimelineLogic.visible(false, stopMs, stopMs + EdgeTimelineLogic.FADE_DELAY_MS))
        assertFalse(
            EdgeTimelineLogic.visible(
                false, stopMs,
                stopMs + EdgeTimelineLogic.FADE_DELAY_MS + EdgeTimelineLogic.FADE_DURATION_MS
            )
        )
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
        state.selectAll(listOf("clip-1", "clip-2"))
        state.requestSendToDevice(DropTarget(DropTargetKind.DEVICE, "Studio Mac", deviceId = "dev-1"))
        val sent = state.confirmSend()
        assertEquals("dev-1", sent?.deviceId)
        assertTrue(state.selectedIds.isEmpty())
        assertNull(state.pendingConfirm)
    }

    @Test
    fun `select all and clear manage the selection set`() {
        val state = ClipDropState()
        state.selectAll(listOf("a", "b", "c"))
        assertEquals(setOf("a", "b", "c"), state.selectedIds)
        state.toggle("b")
        assertEquals(setOf("a", "c"), state.selectedIds)
        state.clear()
        assertFalse(state.selectionActive)
        assertFalse(state.beginDrag()) // empty selection cannot start a drag
    }
}
