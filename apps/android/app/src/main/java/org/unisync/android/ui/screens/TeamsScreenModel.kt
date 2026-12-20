package org.unisync.android.ui.screens

import android.app.Application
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

private const val SELECTED_TEAM = "teams.selected"
private const val NEARBY_REQUEST = "teams.nearbyRequest"
private const val NEARBY_WAITING = "teams.nearbyWaiting"

internal const val HOST_CHOOSES_TEAM = "00000000000000000000000000000000"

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
    var selected by mutableStateOf(prefs.getString(SELECTED_TEAM, null).orEmpty())
        private set
    var busy by mutableStateOf(false)
        private set
    var revision by mutableIntStateOf(0)
        private set
    var feedback by mutableStateOf<TeamFeedback?>(null)
        private set

    private var nearby = NearbyTeamJoin(prefs.getString(NEARBY_REQUEST, null), prefs.getBoolean(NEARBY_WAITING, false))
    private var cancelToCheck: String? = null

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
            update.ended -> feedback = TeamFeedback(false, "The request is no longer pending. Check with the host.")
            cancelCheck != null && cancelCheck == outgoingId ->
                feedback = TeamFeedback(false, "The request is still pending. Check with the host or try cancelling again.")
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
                        else -> e.message ?: "Couldn’t complete this action. Try again."
                    })
                }
            } finally {
                busy = false
                refresh()
            }
        }
    }
}
