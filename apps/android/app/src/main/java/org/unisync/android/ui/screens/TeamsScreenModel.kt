package org.unisync.android.ui.screens

import android.app.Application
import android.content.Intent
import java.util.Base64
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.lifecycle.AndroidViewModel
import androidx.lifecycle.viewModelScope
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.json.JSONObject
import org.unisync.android.nativebridge.UniSyncBridge
import org.unisync.android.ui.theme.UniSyncPrefs

internal fun teamRoleLabel(role: String): String = when (role) {
    "Host" -> "Owner"
    "Co-host" -> "Co-owner"
    else -> role
}

private fun teamErrorLabel(message: String): String = when (message) {
    "Room unavailable. Check that both devices are on the same network or scan the team QR code." ->
        "Team unavailable. Check that both devices are on the same network or scan the team QR code."
    "This QR link belongs to another room." -> "This QR link belongs to another team."
    "Couldn’t join. Check the invite and network with the host, then try again." ->
        "Couldn’t join. Check the invite and network with the team owner, then try again."
    "Invite expired. Ask the host for a new one." -> "Invite expired. Ask the team owner for a new one."
    else -> message
}

private const val TEAM_INVITE_PREFIX = "unisync://team/v1/"

private val TEAM_INVITE_TOKEN = Regex("[A-Za-z0-9_-]+")

internal fun teamInviteLink(input: String): String? = strictTeamInviteLink(input.trim())

private fun strictTeamInviteLink(link: String): String? {
    if (!link.startsWith(TEAM_INVITE_PREFIX) || link.length > 8192) return null
    val token = link.removePrefix(TEAM_INVITE_PREFIX)
    if (!TEAM_INVITE_TOKEN.matches(token)) return null
    val decoded = runCatching { Base64.getUrlDecoder().decode(token) }.getOrNull() ?: return null
    return link.takeIf { Base64.getUrlEncoder().withoutPadding().encodeToString(decoded) == token }
}

internal sealed interface TeamJoinEntry {
    data object Choose : TeamJoinEntry
    data class Invite(val credential: String) : TeamJoinEntry
    data class NearbyDevice(val name: String, val platform: String) : TeamJoinEntry {
        fun matches(deviceName: String, devicePlatform: String): Boolean =
            name == deviceName && platform.equals(devicePlatform, ignoreCase = true)
    }
}

internal fun teamInviteProblem(credential: String, hasRoom: Boolean): String? {
    if (credential.isBlank()) return "Enter the team owner’s six-digit code or paste their team invite link."
    if (teamInviteLink(credential) != null) return null
    val digits = credential.trim().replace(" ", "").replace("-", "")
    if (digits.length != 6 || digits.any { it !in '0'..'9' }) {
        return "Enter six digits or a UniSync team invite link."
    }
    return if (hasRoom) null else "Choose the team for this code. Connect to the same network if it isn’t listed."
}

private const val SELECTED_TEAM = "teams.selected"

internal fun currentTeamId(context: android.content.Context): String? =
    UniSyncPrefs.prefs(context).getString(SELECTED_TEAM, null)?.takeIf { it.isNotBlank() }
private const val NEARBY_REQUEST = "teams.nearbyRequest"
private const val NEARBY_WAITING = "teams.nearbyWaiting"

internal const val HOST_CHOOSES_TEAM = "00000000000000000000000000000000"

internal object TeamPolicyCatalog {
    val durations: LinkedHashMap<String, String> = linkedMapOf(
        "session" to "4 hours",
        "today" to "12 hours",
        "persistent" to "Until closed"
    )
    val joinPolicies: LinkedHashMap<String, String> = linkedMapOf(
        "code_and_nearby" to "Code, QR or nearby approval",
        "code_or_qr_only" to "Code or QR only",
        "locked" to "Locked"
    )
    val deliveryRules: LinkedHashMap<String, String> = linkedMapOf(
        "ask_every_time" to "Ask every time",
        "auto_accept_under_10mb" to "Auto-accept up to 10 MB",
        "auto_accept_all" to "Auto-accept all"
    )

    fun createTeamArgs(
        name: String,
        monogram: String,
        ttl: String,
        joinPolicy: String,
        mesh: Boolean,
        stealth: Boolean
    ): JSONObject {
        require(ttl in durations) { "Unsupported team duration: $ttl" }
        require(joinPolicy in joinPolicies) { "Unsupported join policy: $joinPolicy" }
        val cleanMonogram = monogram.filter { c -> c in 'A'..'Z' || c in 'a'..'z' || c in '0'..'9' }.take(2).uppercase()
        return JSONObject()
            .put("name", name.trim())
            .put("monogram", cleanMonogram)
            .put("ttl", ttl)
            .put("joinPolicy", joinPolicy)
            .put("mesh", mesh)
            .put("stealth", stealth && joinPolicy != "locked")
    }

    fun policyCommand(teamId: String, teamName: String, epoch: Long, currentPolicy: String, nextPolicy: String): TeamCommand? {
        if (nextPolicy == currentPolicy || nextPolicy !in deliveryRules) return null
        val automatic = nextPolicy != "ask_every_time"
        return TeamCommand(
            operation = "policy",
            args = JSONObject().put("id", teamId).put("epoch", epoch).put("policy", nextPolicy),
            success = "Inbox setting saved",
            confirm = if (automatic) deliveryRules[nextPolicy] else null,
            detail = "This setting applies to everyone in $teamName. Flagged sensitive items still require approval."
        )
    }
}

internal data class TeamCommand(
    val operation: String,
    val args: JSONObject,
    val success: String = "",
    val confirm: String? = null,
    val detail: String = "",
    val destructive: Boolean = false
)

internal val JSONObject.teamKey get() = getString("id")

internal suspend fun teamsCall(operation: String, args: JSONObject = JSONObject()) =
    withContext(Dispatchers.IO) { UniSyncBridge.workspace("teams.$operation", args) }

internal data class NearbyTeamJoin(val requestId: String? = null, val waiting: Boolean = false) {
    fun update(outgoingId: String?, receipt: TeamJoinReceipt?, activeTeams: Set<String>): NearbyTeamJoinUpdate {
        val completed = receipt?.takeIf { it.teamId != HOST_CHOOSES_TEAM && it.teamId in activeTeams }
        val joinedTeam = completed?.takeIf { it.requestId == requestId }?.teamId
        // The request list can still contain a prompt read just before the join finished.
        val outgoing = outgoingId?.takeUnless { it == completed?.requestId }
        val tracking = when {
            outgoing != null -> NearbyTeamJoin(outgoing, waiting = true)
            joinedTeam != null -> NearbyTeamJoin()
            else -> copy(waiting = false)
        }
        return NearbyTeamJoinUpdate(tracking, joinedTeam, waiting && outgoing != requestId && joinedTeam == null)
    }

    fun cancel(requestId: String) = if (this.requestId == requestId) NearbyTeamJoin() else this
}

internal data class TeamJoinReceipt(val requestId: String, val teamId: String)
internal data class NearbyTeamJoinUpdate(val tracking: NearbyTeamJoin, val joinedTeam: String?, val ended: Boolean)
internal data class TeamFeedback(val success: Boolean, val text: String)

/** Keeps native commands and their results across tab changes and activity recreation. */
internal class TeamsScreenModel(application: Application) : AndroidViewModel(application) {
    private val prefs = UniSyncPrefs.prefs(application)
    var selected by mutableStateOf(currentTeamId(application).orEmpty())
        private set
    var busy by mutableStateOf(false)
        private set
    var revision by mutableIntStateOf(0)
        private set
    var feedback by mutableStateOf<TeamFeedback?>(null)
        private set

    private var nearby = NearbyTeamJoin(prefs.getString(NEARBY_REQUEST, null), prefs.getBoolean(NEARBY_WAITING, false))
    private var cancelToCheck: String? = null
    var pendingInvite by mutableStateOf<TeamJoinEntry.Invite?>(null)
        private set
    var joinEntry by mutableStateOf<TeamJoinEntry?>(null)
        private set

    fun receiveInviteIntent(intent: Intent?, ignoreHistory: Boolean) {
        if (intent?.action != Intent.ACTION_VIEW) return
        val uri = intent.dataString
        intent.data = null
        if (ignoreHistory && (intent.flags and Intent.FLAG_ACTIVITY_LAUNCHED_FROM_HISTORY) != 0) return
        val link = uri?.let(::strictTeamInviteLink) ?: return
        pendingInvite = TeamJoinEntry.Invite(link)
    }

    fun takePendingInvite(invite: TeamJoinEntry.Invite): Boolean {
        if (pendingInvite !== invite) return false
        pendingInvite = null
        return true
    }

    fun openJoin(entry: TeamJoinEntry) {
        joinEntry = entry
    }

    fun consumeJoin(entry: TeamJoinEntry) {
        if (joinEntry === entry) joinEntry = null
    }

    fun clearJoin() {
        pendingInvite = null
        joinEntry = null
    }

    fun select(id: String) {
        selected = id
        prefs.edit().putString(SELECTED_TEAM, id).apply()
    }

    private fun track(join: NearbyTeamJoin) {
        if (nearby == join) return
        // Retain only the request ID and its waiting state, never the code or device details.
        nearby = join
        prefs.edit().putString(NEARBY_REQUEST, join.requestId).putBoolean(NEARBY_WAITING, join.waiting).apply()
    }

    fun reconcile(outgoingId: String?, receipt: TeamJoinReceipt?, activeTeams: Set<String>): String? {
        val update = nearby.update(outgoingId, receipt, activeTeams)
        update.joinedTeam?.let(::select)
        track(update.tracking)
        val cancelCheck = cancelToCheck
        cancelToCheck = null
        when {
            update.joinedTeam != null -> feedback = TeamFeedback(true, "Joined team")
            update.ended -> feedback = TeamFeedback(false, "The request is no longer pending. Check with the team owner.")
            cancelCheck != null && cancelCheck == outgoingId ->
                feedback = TeamFeedback(false, "The request is still pending. Check with the team owner or try cancelling again.")
        }
        return update.joinedTeam
    }

    fun takeFeedback() {
        feedback = null
    }

    fun refresh() {
        revision++
    }

    fun run(command: TeamCommand, completed: (JSONObject) -> Unit) {
        if (busy) return
        busy = true
        viewModelScope.launch {
            try {
                val result = teamsCall(command.operation, command.args)
                when (command.operation) {
                    "create", "join" -> select(result.teamKey)
                    "respond" -> if (command.args.getBoolean("approve")) {
                        val id = result.teamKey
                        check(id.isNotBlank() && id != HOST_CHOOSES_TEAM)
                        select(id)
                    }
                    "nearby" -> track(NearbyTeamJoin(result.getJSONObject("request").teamKey, waiting = true))
                    "cancelRequest" -> track(nearby.cancel(command.args.getString("requestId")))
                    "leave" -> select("")
                }
                completed(result)
                feedback = TeamFeedback(true, command.success)
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) {
                if (command.operation == "cancelRequest") {
                    // The host may have won the race. Let the next native snapshot resolve it.
                    cancelToCheck = command.args.getString("requestId")
                } else {
                    feedback = TeamFeedback(false, when (command.operation) {
                        "nearby" -> "Couldn’t send the request. Check that the other device is still nearby."
                        "respond" -> "Couldn’t respond. Check whether the request is still pending."
                        else -> e.message?.let(::teamErrorLabel) ?: "Couldn’t complete this action. Try again."
                    })
                }
            } finally {
                busy = false
                refresh()
            }
        }
    }
}
