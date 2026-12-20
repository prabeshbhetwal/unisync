package org.unisync.android.ui.state

import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue

/** PRO-86 Wave 2 — drag-triggered Drop & Queue targets. */
enum class DropTargetKind { DEVICE, PASTE_QUEUE }

/** A drop destination revealed while dragging selected clips. */
data class DropTarget(
    val kind: DropTargetKind,
    val label: String,
    val deviceId: String? = null,
    val online: Boolean = true
)

/** Pure selection/drag rules, unit-tested without Compose. */
object ClipDropLogic {
    fun toggle(selected: Set<String>, id: String): Set<String> =
        if (id in selected) selected - id else selected + id

    /** Dragging is only meaningful with a live selection; the dock stays calm otherwise. */
    fun canDrag(selected: Set<String>): Boolean = selected.isNotEmpty()

    /** Sending to a paired device always asks first; the Paste Queue accepts drops directly. */
    fun requiresConfirmation(target: DropTarget): Boolean = target.kind == DropTargetKind.DEVICE

    /** Offline devices stay visible as targets but cannot receive a drop right now. */
    fun acceptsDrop(target: DropTarget): Boolean = target.kind == DropTargetKind.PASTE_QUEUE || target.online
}

/**
 * Shared selection + drag session for the Clipboard feed and the floating dock.
 * Cancelling a device confirmation preserves the selection; only a successful send
 * (or an explicit Clear) releases it.
 */
class ClipDropState {
    var selectedIds by mutableStateOf(setOf<String>())
        private set
    var dragging by mutableStateOf(false)
        private set
    /** Device target awaiting the user's send confirmation. */
    var pendingConfirm by mutableStateOf<DropTarget?>(null)

    val selectionActive: Boolean get() = selectedIds.isNotEmpty()

    fun toggle(id: String) {
        selectedIds = ClipDropLogic.toggle(selectedIds, id)
    }

    fun selectAll(ids: List<String>) {
        selectedIds = ids.toSet()
    }

    fun clear() {
        selectedIds = emptySet()
    }

    fun beginDrag(): Boolean {
        val can = ClipDropLogic.canDrag(selectedIds)
        dragging = can
        return can
    }

    fun endDrag() {
        dragging = false
    }

    fun requestSendToDevice(target: DropTarget) {
        if (target.kind == DropTargetKind.DEVICE && ClipDropLogic.acceptsDrop(target)) {
            pendingConfirm = target
        }
    }

    /** Cancel keeps the selection intact (PRO-86 requirement). */
    fun cancelConfirm() {
        pendingConfirm = null
    }

    /** A confirmed send completes the session. */
    fun confirmSend(): DropTarget? {
        val target = pendingConfirm
        pendingConfirm = null
        if (target != null) clear()
        return target
    }
}
