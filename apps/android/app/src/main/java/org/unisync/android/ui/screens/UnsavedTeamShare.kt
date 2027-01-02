package org.unisync.android.ui.screens

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.material3.Button
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.CancellationException
import org.unisync.android.ui.components.announced
import org.unisync.android.ui.theme.LocalUniSyncColors

/** The teams a share can go to, and the user to leave out of them. */
internal data class ShareRosters(val teams: List<TeamRoster>, val selfUserId: String)

/**
 * Team recipients for content that is still only in memory. The team checks need a stored clip, and
 * a stored clip syncs with the user's own devices (the engine has no local-only save), so nothing is
 * stored before [onContinue], which is the Send press itself.
 */
@Composable
internal fun UnsavedTeamsDestination(
    state: ShareDraftState,
    repository: ShareSheetRepository,
    onSetUpTeam: () -> Unit,
    onContinue: () -> Unit
) {
    val colors = LocalUniSyncColors.current
    var attempt by remember { mutableIntStateOf(0) }
    var rosters by remember(attempt) { mutableStateOf<ShareRosters?>(null) }
    var failed by remember(attempt) { mutableStateOf(false) }
    LaunchedEffect(attempt) {
        try {
            rosters = repository.rosters()
        } catch (e: CancellationException) {
            throw e
        } catch (_: Exception) {
            failed = true
        }
    }
    val loaded = rosters
    if (failed) {
        Text("Couldn't load your teams.", Modifier.announced(), color = colors.status.warning.fg)
        TextButton(onClick = { attempt++ }) { Text("Retry") }
        return
    }
    if (loaded == null) {
        LinearProgressIndicator(Modifier.fillMaxWidth())
        return
    }
    if (loaded.teams.isEmpty()) {
        Text(
            "No teams yet.",
            style = MaterialTheme.typography.bodySmall,
            color = colors.text.secondary
        )
        TextButton(onClick = onSetUpTeam, enabled = !state.busy) { Text("Create or join a team") }
        return
    }
    val recipients = ShareSheetLogic.recipientCount(state.teamSelections, loaded.teams, loaded.selfUserId)
    Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
        loaded.teams.forEach { roster ->
            TeamShareRow(
                roster = roster,
                selfUserId = loaded.selfUserId,
                selection = state.teamSelections[roster.id] ?: TeamShareSelection(),
                expanded = roster.id in state.expandedTeamIds,
                enabled = !state.busy && ShareSheetLogic.receivers(roster, loaded.selfUserId).isNotEmpty(),
                onToggleExpanded = { state.toggleTeamExpanded(roster.id) },
                onToggleWholeTeam = { state.toggleWholeTeam(roster.id) },
                onToggleMember = { userId -> state.toggleTeamMember(roster.id, userId) }
            )
        }
        Text(
            "UniSync saves a copy on this phone and checks it for private details before sending to the selected recipients. " +
                "Your other paired devices won’t receive this copy.",
            style = MaterialTheme.typography.bodySmall,
            color = colors.text.secondary
        )
        Button(
            onClick = {
                state.teamSelections =
                    ShareSheetLogic.explicitTargets(state.teamSelections, loaded.teams, loaded.selfUserId)
                onContinue()
            },
            enabled = !state.busy && recipients > 0,
            modifier = Modifier.fillMaxWidth()
        ) {
            Text(
                when {
                    state.busy -> "Saving…"
                    recipients == 0 -> "Choose recipients"
                    recipients == 1 -> "Save, check and send to 1 recipient"
                    else -> "Save, check and send to $recipients recipients"
                }
            )
        }
    }
}
