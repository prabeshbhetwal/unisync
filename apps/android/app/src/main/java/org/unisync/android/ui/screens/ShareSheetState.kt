package org.unisync.android.ui.screens

import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import org.json.JSONArray
import org.json.JSONObject

/**
 * PRO-86 Wave 2 — compact bottom share sheet state.
 *
 * Strict draft isolation (REMOTE_AND_SHARE.md): the Clipboard `description`, the Circle
 * `note` and the Teams `message` are completely separate fields. Switching destinations
 * never leaks one into another — there is no fallback between them on the wire either.
 */
enum class ShareDestination(val label: String) {
    CLIPBOARD("Clipboard"),
    CIRCLE("Circle"),
    TEAMS("Teams")
}

/** Selection within one team: whole-team, or any combination of individual members. */
internal data class TeamShareSelection(
    val allMembers: Boolean = false,
    val userIds: Set<String> = emptySet()
) {
    val isEmpty: Boolean get() = !allMembers && userIds.isEmpty()
}

/** Result of one team inside a completed multi-team submission (wire: `TeamResult`). */
internal data class TeamSubmitResult(
    val teamId: String?,
    val submitted: Boolean,
    val error: String?
)

/** Wire: `Submission` from `dispatch.sendMultiTeam` / `dispatch.undoMultiTeam` / `dispatch.multiTeamResult`. */
internal data class MultiTeamSubmission(
    val state: String,
    val undoId: String?,
    val results: List<TeamSubmitResult>
) {
    val isPending: Boolean get() = state == "pending" || state == "submitting"
    val isComplete: Boolean get() = state == "complete"
    val isCancelled: Boolean get() = state == "cancelled"
}

/** Pure share-sheet rules, unit-tested without Compose or the native engine. */
internal object ShareSheetLogic {
    const val MAX_TEAM_TARGETS = 32
    const val MAX_MESSAGE_BYTES = 4096
    val UNDO_DELAY_OPTIONS = listOf(0, 5, 10, 30)

    /** Whole-team toggle: entering whole-team clears explicit picks; leaving it keeps them empty. */
    fun toggleWholeTeam(selection: TeamShareSelection): TeamShareSelection =
        if (selection.allMembers) TeamShareSelection() else TeamShareSelection(allMembers = true)

    /** Picking an individual member always leaves whole-team mode (explicit selectors win). */
    fun toggleMember(selection: TeamShareSelection, userId: String): TeamShareSelection {
        val next = if (userId in selection.userIds) selection.userIds - userId else selection.userIds + userId
        return TeamShareSelection(allMembers = false, userIds = next)
    }

    /** Live recipient count: distinct recipient users across every targeted team. */
    fun recipientCount(
        selections: Map<String, TeamShareSelection>,
        rosters: List<TeamRoster>,
        selfUserId: String?
    ): Int {
        val recipients = mutableSetOf<String>()
        for ((teamId, selection) in selections) {
            if (selection.isEmpty) continue
            val roster = rosters.firstOrNull { it.id == teamId } ?: continue
            val members = roster.members.filter { it.id != selfUserId }
            if (selection.allMembers) {
                recipients += members.map { it.id }
            } else {
                recipients += selection.userIds.filter { uid -> members.any { it.id == uid } }
            }
        }
        return recipients.size
    }

    /** Validation per the wire contract: 1–32 targets, each with members or explicit all_members. */
    fun validateTargets(selections: Map<String, TeamShareSelection>): String? {
        val active = selections.filterValues { !it.isEmpty }
        if (active.isEmpty()) return "Choose at least one team or member"
        if (active.size > MAX_TEAM_TARGETS) return "Too many teams (max $MAX_TEAM_TARGETS)"
        return null
    }

    /** Builds the `team_targets` array for `dispatch.sendMultiTeam` (input order preserved). */
    fun buildTeamTargets(selections: Map<String, TeamShareSelection>): JSONArray {
        val targets = JSONArray()
        for ((teamId, selection) in selections) {
            if (selection.isEmpty) continue
            val target = JSONObject().put("team_id", teamId)
            if (selection.allMembers) {
                target.put("all_members", true)
            } else {
                target.put("recipient_user_ids", JSONArray(selection.userIds.sorted()))
            }
            targets.put(target)
        }
        return targets
    }

    /**
     * Builds the exact `dispatch.sendMultiTeam` argument object. The Team message is the only
     * shared text — trimmed, omitted when blank, never sourced from Clipboard or Circle drafts.
     */
    fun buildSendMultiTeamRequest(
        selections: Map<String, TeamShareSelection>,
        itemIds: List<String>,
        reviewVersions: Map<String, String>,
        teamMessage: String,
        undoDelaySecs: Int
    ): JSONObject {
        val args = JSONObject()
            .put("team_targets", buildTeamTargets(selections))
            .put("item_ids", JSONArray(itemIds))
            .put(
                "review_versions",
                JSONObject().apply {
                    for (id in itemIds) {
                        reviewVersions[id]?.let { put(id, it) }
                    }
                }
            )
        val message = teamMessage.trim()
        if (message.isNotEmpty()) args.put("message", message)
        if (undoDelaySecs > 0) args.put("undo_delay_secs", undoDelaySecs)
        return args
    }

    /** Builds `share.setMetadata` args; blank descriptions clear via explicit null. */
    fun buildSetMetadataRequest(itemId: String, ticket: String, description: String): JSONObject =
        JSONObject()
            .put("item_id", itemId)
            .put("ticket", ticket)
            .put("description", description.trim().ifEmpty { JSONObject.NULL })

    /** Builds `share.tag` args with trimmed, de-duplicated tags. */
    fun buildTagRequest(itemId: String, ticket: String, tags: List<String>): JSONObject =
        JSONObject()
            .put("item_id", itemId)
            .put("ticket", ticket)
            .put("tags", JSONArray(tags.map { it.trim() }.filter { it.isNotEmpty() }.distinct()))

    /** Parses the `Submission` union from any of the three multi-team operations. */
    fun parseSubmission(data: JSONObject): MultiTeamSubmission {
        val results = data.optJSONArray("results")?.let { arr ->
            (0 until arr.length()).map { i ->
                val o = arr.optJSONObject(i) ?: JSONObject()
                TeamSubmitResult(
                    teamId = o.optString("team_id").takeIf { it.isNotBlank() && it != "null" },
                    submitted = o.optBoolean("submitted", false),
                    error = o.optString("error").takeIf { it.isNotBlank() && it != "null" }
                )
            }
        }.orEmpty()
        return MultiTeamSubmission(
            state = data.optString("state"),
            undoId = data.optString("undo_id").takeIf { it.isNotBlank() && it != "null" },
            results = results
        )
    }

    /** Human summary of a completed submission, e.g. "Sent to 2 teams" or the first error. */
    fun completionSummary(submission: MultiTeamSubmission): String {
        if (submission.isCancelled) return "Team send cancelled"
        val submitted = submission.results.count { it.submitted }
        val failed = submission.results.filter { !it.submitted }
        return when {
            submitted > 0 && failed.isEmpty() ->
                if (submitted == 1) "Sent to 1 team" else "Sent to $submitted teams"
            submitted > 0 -> "Sent to $submitted of ${submission.results.size} teams"
            else -> failed.firstOrNull()?.error ?: "Team send failed"
        }
    }
}

/**
 * Compose-observable share draft. Every destination keeps its own private text field;
 * switching [destination] never copies content between them.
 */
internal class ShareDraftState {
    var destination by mutableStateOf(ShareDestination.CLIPBOARD)
    var clipboardDescription by mutableStateOf("")
    var circleNote by mutableStateOf("")
    var teamMessage by mutableStateOf("")
    var tagsText by mutableStateOf("")
    var circleDeviceIds by mutableStateOf(setOf<String>())
    var teamSelections by mutableStateOf(mapOf<String, TeamShareSelection>())
    var expandedTeamIds by mutableStateOf(setOf<String>())
    var undoDelaySecs by mutableIntStateOf(10)

    fun tags(): List<String> = tagsText.split(',', '\n').map { it.trim() }.filter { it.isNotEmpty() }.distinct()

    fun toggleCircleDevice(deviceId: String) {
        circleDeviceIds = if (deviceId in circleDeviceIds) circleDeviceIds - deviceId else circleDeviceIds + deviceId
    }

    fun selectAllCircleDevices(deviceIds: List<String>) {
        circleDeviceIds = if (circleDeviceIds.containsAll(deviceIds)) emptySet() else deviceIds.toSet()
    }

    fun toggleWholeTeam(teamId: String) {
        val current = teamSelections[teamId] ?: TeamShareSelection()
        teamSelections = teamSelections + (teamId to ShareSheetLogic.toggleWholeTeam(current))
    }

    fun toggleTeamMember(teamId: String, userId: String) {
        val current = teamSelections[teamId] ?: TeamShareSelection()
        teamSelections = teamSelections + (teamId to ShareSheetLogic.toggleMember(current, userId))
    }

    fun toggleTeamExpanded(teamId: String) {
        expandedTeamIds = if (teamId in expandedTeamIds) expandedTeamIds - teamId else expandedTeamIds + teamId
    }
}
