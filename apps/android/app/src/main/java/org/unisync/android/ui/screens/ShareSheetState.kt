package org.unisync.android.ui.screens

import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import org.json.JSONArray
import org.json.JSONObject
import org.unisync.android.nativebridge.PeerInfo
import org.unisync.android.ui.state.PendingShare
import org.unisync.android.ui.state.storedForCircle

/**
 * PRO-86 Wave 2 — compact bottom share sheet state.
 *
 * Strict draft isolation (REMOTE_AND_SHARE.md): the Clipboard `description`, the Circle
 * `note` and the Teams `message` are completely separate fields. Switching destinations
 * never leaks one into another — there is no fallback between them on the wire either.
 */
enum class ShareDestination(val label: String) {
    CLIPBOARD("Clipboard"),
    CIRCLE("Devices"),
    TEAMS("Team")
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
    val error: String?,
    val status: String = if (submitted) "Submitted" else "Failed"
)

/** Wire: `Submission` from `dispatch.sendMultiTeam` / `dispatch.undoMultiTeam` / `dispatch.multiTeamResult`. */
internal data class MultiTeamSubmission(
    val state: String,
    val undoId: String?,
    val results: List<TeamSubmitResult>
) {
    val isPending: Boolean get() = state == "pending" || state == "submitting"
    val isComplete: Boolean get() = state in setOf("complete", "completed", "partial_failure", "failed")
    val isCancelled: Boolean get() = state == "cancelled"
}

/** A review belongs to one exact set of clip versions and one known local identity. */
internal data class TeamShareReview(
    val rosters: List<TeamRoster>,
    val selfUserId: String,
    val reviewVersions: Map<String, String>,
    val warnings: List<String>,
    val overrideIds: Set<String>
) {
    fun validTargets(selections: Map<String, TeamShareSelection>): Boolean =
        selections.filterValues { !it.isEmpty }.all { (teamId, selection) ->
            val roster = rosters.firstOrNull { it.id == teamId }
            val allowed = ShareSheetLogic.receivers(roster, selfUserId).map { it.id }
            allowed.isNotEmpty() && allowed.containsAll(selection.userIds)
        }
}

/** Pure share-sheet rules, unit-tested without Compose or the native engine. */
internal object ShareSheetLogic {
    const val MAX_TEAM_TARGETS = 32
    const val MAX_MESSAGE_BYTES = 4096
    val UNDO_DELAY_OPTIONS = listOf(0, 5, 10, 30)

    fun messageBytes(text: String): Int = text.encodeToByteArray().size

    fun messageFits(text: String): Boolean = messageBytes(text) <= MAX_MESSAGE_BYTES

    fun review(
        ids: List<String>,
        clips: DispatchClipsResult,
        screen: ShieldScreenResult,
        rosters: List<TeamRoster>
    ): TeamShareReview {
        check(clips.localUserId.isNotBlank()) { "Could not verify your team identity." }
        val versions = linkedMapOf<String, String>()
        val warnings = linkedSetOf<String>()
        val overrides = linkedSetOf<String>()
        val byId = clips.clips.associateBy { it.id }
        check(clips.missingIds.isEmpty()) { "Some clips are no longer available." }
        for (id in ids) {
            val clip = checkNotNull(byId[id]) { "Clip unavailable. Refresh and review again." }
            val version = clip.reviewVersion
            check(version != null && version.matches(Regex("[0-9a-fA-F]{64}"))) { "Missing clip review version." }
            versions[id] = version
            val verdict = checkNotNull(screen.verdicts[id]) { "The safety check is not finished." }
            check(screen.pendingOcrCount == 0 && clip.ocrStatus != ClipOcrStatus.PENDING && !verdict.pendingOcrAdvisory) {
                "OCR is still scanning. Review again after scanning finishes."
            }
            if ((clips.spacesEnabled || screen.spacesEnabled) && clip.spaceId == DispatchTargetSpace.PERSONAL) {
                warnings += "This shares a Personal Space clip with a team."
            }
            verdict.findings.forEach { finding ->
                warnings += "Layer ${finding.layer} · ${finding.label} — ${finding.reason}"
            }
            if (verdict.excludedByDefault) {
                check(verdict.isOverridable) { "This clip looks private and can't be shared." }
                overrides += id
                warnings += "Sharing it anyway limits availability to 15 minutes."
            }
        }
        return TeamShareReview(rosters, clips.localUserId, versions, warnings.toList(), overrides)
    }

    /** Whole-team toggle: entering whole-team clears explicit picks; leaving it keeps them empty. */
    fun toggleWholeTeam(selection: TeamShareSelection): TeamShareSelection =
        if (selection.allMembers) TeamShareSelection() else TeamShareSelection(allMembers = true)

    /** Picking an individual member always leaves whole-team mode (explicit selectors win). */
    fun toggleMember(selection: TeamShareSelection, userId: String): TeamShareSelection {
        val next = if (userId in selection.userIds) selection.userIds - userId else selection.userIds + userId
        return TeamShareSelection(allMembers = false, userIds = next)
    }

    /** Who a share to [roster] can reach: everyone but the user, if they have a device in the team. */
    fun receivers(roster: TeamRoster?, selfUserId: String?): List<TeamRosterMember> =
        TeamDispatchLogic.nonSelfMembers(roster, selfUserId).filter { it.devices.isNotEmpty() }

    /**
     * Names every recipient in [rosters], the list on screen, so someone who joins a team after the
     * user pressed Send is not included.
     */
    fun explicitTargets(
        selections: Map<String, TeamShareSelection>,
        rosters: List<TeamRoster>,
        selfUserId: String?
    ): Map<String, TeamShareSelection> = selections.mapValues { (teamId, selection) ->
        val ids = receivers(rosters.firstOrNull { it.id == teamId }, selfUserId).map { it.id }.toSet()
        TeamShareSelection(userIds = if (selection.allMembers) ids else selection.userIds intersect ids)
    }

    /** Live recipient count: distinct recipient users across every targeted team. */
    fun recipientCount(
        selections: Map<String, TeamShareSelection>,
        rosters: List<TeamRoster>,
        selfUserId: String?
    ): Int = explicitTargets(selections, rosters, selfUserId).values.flatMap { it.userIds }.toSet().size

    /** Validation per the wire contract: 1–32 targets, each with members or explicit all_members. */
    fun validateTargets(selections: Map<String, TeamShareSelection>): String? {
        val active = selections.filterValues { !it.isEmpty }
        if (active.isEmpty()) return "Choose at least one team or member"
        if (active.size > MAX_TEAM_TARGETS) return "Too many teams (max $MAX_TEAM_TARGETS)"
        return null
    }

    /** Builds the `team_targets` array for `dispatch.sendMultiTeam` (input order preserved). */
    fun buildTeamTargets(
        selections: Map<String, TeamShareSelection>,
        overrideIds: Set<String> = emptySet()
    ): JSONArray {
        val targets = JSONArray()
        for ((teamId, selection) in selections) {
            if (selection.isEmpty) continue
            val target = JSONObject().put("team_id", teamId)
            if (selection.allMembers) {
                target.put("all_members", true)
            } else {
                target.put("recipient_user_ids", JSONArray(selection.userIds.sorted()))
            }
            if (overrideIds.isNotEmpty()) target.put("overridden_secret_item_ids", JSONArray(overrideIds.toList()))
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
        undoDelaySecs: Int,
        overrideIds: Set<String> = emptySet()
    ): JSONObject {
        require(messageFits(teamMessage)) { "This message is too long" }
        require(itemIds.isNotEmpty() && itemIds.size <= 256 && reviewVersions.keys.containsAll(itemIds)) {
            "Review every clip before sending."
        }
        require(itemIds.containsAll(overrideIds))
        val args = JSONObject()
            .put("team_targets", buildTeamTargets(selections, overrideIds))
            .put("item_ids", JSONArray(itemIds))
            .put(
                "review_versions",
                JSONObject().apply {
                    for (id in itemIds) {
                        reviewVersions[id]?.let { put(id, it) }
                    }
                }
            )
        if (overrideIds.isNotEmpty()) args.put("ttl_secs", DispatchTtlPreset.OVERRIDE_MAX_TTL_SECS)
        val message = teamMessage.trim()
        if (message.isNotEmpty()) args.put("message", message)
        if (undoDelaySecs > 0) args.put("undo_delay_secs", undoDelaySecs)
        return args
    }

    /** Builds `share.setMetadata` args; blank descriptions clear via explicit null. */
    fun buildSetMetadataRequest(itemId: String, ticket: String, description: String): JSONObject {
        require(messageFits(description)) { "This description is too long" }
        return JSONObject()
            .put("item_id", itemId)
            .put("ticket", ticket)
            .put("description", description.trim().ifEmpty { JSONObject.NULL })
    }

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
                val submitted = o.optBoolean("submitted", false)
                TeamSubmitResult(
                    teamId = o.optString("team_id").takeIf { it.isNotBlank() && it != "null" },
                    submitted = submitted,
                    status = (o.opt("status") as? String)?.takeIf { it.isNotBlank() }
                        ?: if (submitted) "Submitted" else "Failed",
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
internal class ShareDraftState(caption: String = "") {
    var destination by mutableStateOf(ShareDestination.CLIPBOARD)
    var clipboardDescription by mutableStateOf(caption)
    var circleNote by mutableStateOf(caption)
    var teamMessage by mutableStateOf(caption)
    var tagsText by mutableStateOf("")
    var taggedTickets by mutableStateOf(emptySet<String>())
        private set

    fun tagsSaved(ticket: String) {
        taggedTickets = taggedTickets + ticket
    }
    var circleDeviceIds by mutableStateOf(setOf<String>())
    var pendingCircleFileChosen by mutableStateOf(false)
        private set
    var teamSelections by mutableStateOf(mapOf<String, TeamShareSelection>())
    var expandedTeamIds by mutableStateOf(setOf<String>())
    var undoDelaySecs by mutableIntStateOf(10)

    var busy by mutableStateOf(false)

    /** Set when Send was pressed before the content was saved: the saved copy is checked, then sent. */
    var sendAfterReview by mutableStateOf(false)
    var error by mutableStateOf<String?>(null)
    var notice by mutableStateOf<String?>(null)
    var pendingUndoId by mutableStateOf<String?>(null)
        private set
    var undoing by mutableStateOf(false)
    var undoClosed by mutableStateOf(false)
        private set
    var teamResults by mutableStateOf<List<TeamSubmitResult>>(emptyList())
        private set

    fun beginSend() {
        busy = true
        error = null
        notice = null
        undoClosed = false
        teamResults = emptyList()
    }

    fun stop(message: String?) {
        pendingUndoId = null
        busy = false
        error = message
        notice = null
        undoClosed = false
    }

    /** All three FFI operations use the same union. Return true only for full success. */
    fun accept(submission: MultiTeamSubmission, fromUndo: Boolean = false): Boolean {
        if (submission.isPending) {
            val id = submission.undoId ?: pendingUndoId
            if (id == null) {
                stop("Missing send status. Check team history before retrying.")
            } else {
                pendingUndoId = id
                busy = true
                undoClosed = undoClosed || fromUndo || submission.state == "submitting"
            }
            return false
        }
        if (submission.isCancelled) {
            stop(null)
            notice = ShareSheetLogic.completionSummary(submission)
            return false
        }
        if (!submission.isComplete) {
            stop("Unknown send status. Check team history before retrying.")
            return false
        }
        // Rust returns state=complete for mixed results too. Order is stable even for null team IDs.
        val active = teamSelections.filterValues { !it.isEmpty }
        val ids = active.keys.toList()
        teamResults = submission.results.mapIndexed { index, result ->
            if (result.teamId == null) result.copy(teamId = ids.getOrNull(index)) else result
        }
        val submitted = teamResults.filter { it.submitted }.mapNotNull { it.teamId }.toSet()
        teamSelections = active.filterKeys { it !in submitted }
        val success = submission.state in setOf("complete", "completed") && active.isNotEmpty() &&
            teamSelections.isEmpty() && teamResults.size == active.size && teamResults.all { it.submitted }
        stop(if (success) null else "Some teams did not receive this submission. Review the results and retry.")
        return success
    }

    fun tags(): List<String> = tagsText.split(',', '\n').map { it.trim() }.filter { it.isNotEmpty() }.distinct()

    fun toggleCircleDevice(deviceId: String) {
        circleDeviceIds = if (deviceId in circleDeviceIds) circleDeviceIds - deviceId else circleDeviceIds + deviceId
    }

    fun selectAllCircleDevices(deviceIds: List<String>) {
        circleDeviceIds = if (circleDeviceIds.containsAll(deviceIds)) emptySet() else deviceIds.toSet()
    }

    fun pendingCircleUsesFiles(
        pending: PendingShare,
        alreadyStored: Boolean,
        targets: List<PeerInfo>,
        peers: List<PeerInfo>
    ): Boolean = pendingCircleFileChosen || pending.attachments.isNotEmpty() ||
        (!alreadyStored && !pending.storedForCircle(targets, peers))

    fun keepPendingCircleFileRoute() {
        pendingCircleFileChosen = true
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
