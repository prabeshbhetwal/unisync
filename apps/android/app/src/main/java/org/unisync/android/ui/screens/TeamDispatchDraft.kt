package org.unisync.android.ui.screens

import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.lifecycle.ViewModel
import androidx.lifecycle.viewModelScope
import kotlinx.coroutines.launch

/** Keeps an unfinished dispatch while the screen is rotated or left. */
internal class TeamDispatchHolder : ViewModel() {
    private var ids: List<String>? = null
    private var controller = TeamDispatchController()

    /** True from a confirmed send until the engine has answered, whatever happens to the screen. */
    var sending by mutableStateOf(false)
        private set

    /** Runs a confirmed send. Rotating or leaving the screen can't cut it off and lose its result. */
    fun send(action: suspend () -> Unit) {
        if (sending) return
        sending = true
        viewModelScope.launch {
            try {
                action()
            } finally {
                sending = false
            }
        }
    }

    fun controllerFor(initialIds: List<String>): TeamDispatchController {
        if (ids != initialIds) {
            // Opening the screen for other clips starts a new draft.
            if (ids != null) controller = TeamDispatchController()
            ids = initialIds.toList()
        }
        return controller
    }

    /** A finished dispatch is not a draft: the next visit starts again with the chosen clips. */
    fun screenLeft() {
        if (sending || controller.lastSent == null || controller.state.hasDraft) return
        ids = null
        controller = TeamDispatchController()
    }
}

private val TeamDispatchUiState.hasDraft: Boolean
    get() = selectedSendClipIds.isNotEmpty() || splitRoutesByClip.isNotEmpty() || sendNote.isNotBlank()

/** The choices behind a sent dispatch, so they can be reviewed and sent again. */
internal data class SentDraft(
    val batchId: String,
    val teamId: String?,
    val mode: DispatchMode,
    val clipIds: Set<String>,
    val note: String,
    val routes: Map<String, Set<String>>,
    val deviceOnlyRoutes: Map<String, Map<String, String>>,
    val notesByMember: Map<String, String>
)

internal fun TeamDispatchUiState.sentDraft(batchId: String) = SentDraft(
    batchId = batchId,
    teamId = selectedTeamId,
    mode = mode,
    clipIds = selectedSendClipIds,
    note = sendNote,
    routes = splitRoutesByClip,
    deviceOnlyRoutes = splitDeviceOnlyRoutes,
    notesByMember = splitNotesByMember
)

/** A sent draft must not stay ready to send a second time. */
internal fun TeamDispatchUiState.withoutDraft() = copy(
    selectedSendClipIds = emptySet(),
    sendNote = "",
    splitCheckedClipIds = emptySet(),
    splitRoutesByClip = emptyMap(),
    splitDeviceOnlyRoutes = emptyMap(),
    splitNotesByMember = emptyMap(),
    overriddenClipIds = emptySet(),
    confirmOverrideClipId = null
)

/** Restores [draft] for review. Clips that are gone are left out and nothing is sent. */
internal fun TeamDispatchUiState.restore(draft: SentDraft): TeamDispatchUiState {
    val available = clips.filter { it.readyForDispatch }.map { it.id }.toSet()
    return copy(
        section = DispatchSection.COMPOSE,
        mode = draft.mode,
        poolFilter = DispatchPoolFilter.ALL,
        selectedSendClipIds = draft.clipIds.intersect(available),
        sendNote = draft.note,
        splitRoutesByClip = draft.routes.filterKeys { it in available },
        splitDeviceOnlyRoutes = draft.deviceOnlyRoutes.filterKeys { it in available },
        splitNotesByMember = draft.notesByMember,
        dispatchError = null
    )
}

/** What happened to a cancel request, and whether it stopped the delivery. */
internal fun cancelMessage(result: CancelDispatchResult, deviceName: String): Pair<Boolean, String> = when {
    result.cancelled -> true to "Dispatch cancelled ($deviceName)"
    result.state == DispatchWireState.ACCEPTED_VERIFIED -> false to "Already delivered to $deviceName"
    result.state == DispatchWireState.DECLINED -> false to "$deviceName had already declined this"
    else -> false to "Not cancelled. Check the delivery status for $deviceName."
}

private const val REVIEW_LINES = 6

private fun DispatchClip.reviewName(): String = (fileName ?: urlTitle ?: previewText)
    .replace(Regex("\\s+"), " ").trim().ifEmpty { primaryType }
    .let { if (it.length > 60) it.take(59) + "…" else it }

/** Names the clips and people a send would reach, for the confirmation dialog. */
internal fun TeamDispatchUiState.reviewSummary(): String {
    val split = mode == DispatchMode.SPLIT_ROUTE
    val ids = if (split) splitRoutesByClip.filterValues { it.isNotEmpty() }.keys else selectedSendClipIds
    val routed = splitRoutesByClip.values.flatten().toSet()
    val people = recipients.filter { member ->
        when {
            split -> member.id in routed
            sendScope == TeamSendScope.ENTIRE_TEAM -> !sendOnlineOnly || member.devices.any { it.online }
            else -> {
                val chosen = selectedDevicesByMember[member.id].orEmpty()
                member.devices.any { it.id in chosen && (!sendOnlineOnly || it.online) }
            }
        }
    }.map { it.name }
    val names = clips.filter { it.id in ids }.map { clip ->
        val warning = if (verdicts[clip.id]?.excludedByDefault == true) " (looks private)" else ""
        clip.reviewName() + warning
    }
    fun list(items: List<String>) = items.take(REVIEW_LINES).joinToString("\n") { "• $it" } +
        if (items.size > REVIEW_LINES) "\n• and ${items.size - REVIEW_LINES} more" else ""
    return "To\n${list(people)}\n\nClips\n${list(names)}"
}
