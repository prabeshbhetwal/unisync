package org.unisync.android.ui.screens

import android.view.WindowManager
import androidx.activity.compose.LocalActivity
import androidx.compose.foundation.clickable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.State
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.window.DialogProperties
import androidx.compose.ui.window.SecureFlagPolicy
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.compose.currentStateAsState
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.json.JSONObject
import org.unisync.android.nativebridge.UniSyncBridge
import org.unisync.android.ui.components.PillStyle
import org.unisync.android.ui.components.QrCodeCard
import org.unisync.android.ui.components.SectionLabel
import org.unisync.android.ui.components.UniSyncCard
import org.unisync.android.ui.components.UniSyncIcons
import org.unisync.android.ui.components.UniSyncPill
import org.unisync.android.ui.state.ClipActions
import org.unisync.android.ui.theme.UniSyncSpacing
import org.unisync.android.ui.theme.UniSyncTheme
import java.text.DateFormat
import java.util.Date

private val teamDurations = linkedMapOf("session" to "4 hours", "today" to "12 hours", "persistent" to "Until dissolved")
private val teamAccess = linkedMapOf(
    "code_and_nearby" to "Code, QR or nearby approval",
    "code_or_qr_only" to "Code or QR only",
    "locked" to "Locked"
)
private val deliveryRules = linkedMapOf(
    "ask_every_time" to "Ask every time",
    "auto_accept_under_10mb" to "Auto-accept up to 10 MB",
    "auto_accept_all" to "Auto-accept all"
)

private fun JSONObject.rows(key: String): List<JSONObject> {
    val array = optJSONArray(key) ?: return emptyList()
    return List(array.length()) { array.getJSONObject(it) }
}

private val JSONObject.teamKey get() = getString("id")
private val JSONObject.titleText get() = getString("name")
private fun JSONObject.target() = JSONObject().put("id", teamKey).put("epoch", getLong("epoch"))
private fun expiryText(ms: Long) = if (ms > 0) {
    "Expires " + DateFormat.getDateTimeInstance(DateFormat.SHORT, DateFormat.SHORT).format(Date(ms))
} else "Until dissolved"

private data class TeamCommand(
    val operation: String,
    val args: JSONObject,
    val success: String = "",
    val confirm: String? = null,
    val detail: String = "",
    val destructive: Boolean = false
)

private suspend fun teamsCall(operation: String, args: JSONObject = JSONObject()) =
    withContext(Dispatchers.IO) { UniSyncBridge.workspace("teams.$operation", args) }

@Composable
fun TeamsScreen(actions: ClipActions, modifier: Modifier = Modifier) {
    val scope = rememberCoroutineScope()
    val lifecycle by LocalLifecycleOwner.current.lifecycle.currentStateAsState()
    val scroll = rememberLazyListState()
    var state by remember { mutableStateOf<JSONObject?>(null) }
    var selected by remember { mutableStateOf("") }
    var form by remember { mutableStateOf("") }
    var busy by remember { mutableStateOf(false) }
    var revision by remember { mutableIntStateOf(0) }
    var loadFailed by remember { mutableStateOf(false) }
    var confirmation by remember { mutableStateOf<TeamCommand?>(null) }
    // Invitations and user-entered credentials are never persisted in saved instance state.
    var invite by remember { mutableStateOf<JSONObject?>(null) }
    var credential by remember { mutableStateOf("") }
    var roomId by remember { mutableStateOf("") }
    var scanner by remember { mutableStateOf(false) }
    val foreground = lifecycle == Lifecycle.State.RESUMED
    var pending by remember { mutableStateOf<String?>(null) }
    var requests by remember { mutableStateOf(emptyList<JSONObject>()) }

    // The join field and the verification cards live in the Activity window.
    // Keep it protected through onPause and never undo an existing secure flag.
    val window = LocalActivity.current?.window
    val protect = form == "join" || scanner || requests.isNotEmpty() || confirmation?.operation == "respond"
    DisposableEffect(window, protect) {
        val secure = WindowManager.LayoutParams.FLAG_SECURE
        val added = protect && window != null && (window.attributes.flags and secure) == 0
        if (added) window?.addFlags(secure)
        onDispose { if (added) window?.clearFlags(secure) }
    }

    LaunchedEffect(lifecycle) {
        if (lifecycle < Lifecycle.State.STARTED) scanner = false
        if (!foreground) {
            invite = null
            credential = ""
            confirmation = null
        }
    }
    LaunchedEffect(foreground, busy, revision) {
        if (!foreground || busy) return@LaunchedEffect
        while (isActive) {
            val current = revision
            try {
                val result = teamsCall("state")
                if (current != revision || busy) return@LaunchedEffect
                val prompts = result.rows("requests")
                val waiting = prompts.firstOrNull { !it.getBoolean("incoming") }?.getString("teamId")
                val teams = result.rows("teams")
                pending?.let { previous ->
                    if (waiting == null) {
                        if (teams.any { it.teamKey == previous }) {
                            selected = previous
                            form = ""
                            credential = ""
                            roomId = ""
                            actions.message("Joined team")
                        } else {
                            actions.message("Request ended without joining. Check with the host.")
                        }
                    }
                }
                if (invite != null && teams.none { it.teamKey == invite?.teamKey && it.getBoolean("canInvite") }) {
                    invite = null
                }
                requests = prompts
                pending = waiting
                state = result
                loadFailed = false
            } catch (e: CancellationException) {
                throw e
            } catch (_: Exception) {
                if (current == revision) {
                    invite = null
                    confirmation = null
                    requests = emptyList()
                    loadFailed = true
                }
            }
            delay(if (pending != null || form == "join") 1500L else 3000L)
        }
    }

    fun run(command: TeamCommand) {
        if (busy) return
        busy = true
        revision++
        scope.launch {
            try {
                val result = teamsCall(command.operation, command.args)
                when (command.operation) {
                    "respond" -> if (result.has("id")) {
                        selected = result.teamKey
                        form = ""
                        credential = ""
                        roomId = ""
                    }
                    "create", "join" -> {
                        selected = result.teamKey
                        form = ""
                        credential = ""
                        roomId = ""
                        scroll.scrollToItem(0)
                    }
                    "nearby" -> {
                        pending = command.args.teamKey
                        if (lifecycle == Lifecycle.State.RESUMED) {
                            requests = listOf(result.getJSONObject("request")) + requests.filter { it.getBoolean("incoming") }
                        }
                        form = ""
                        credential = ""
                        roomId = ""
                        scroll.scrollToItem(0)
                    }
                    "cancelRequest" -> {
                        pending = null
                        requests = requests.filter { it.getBoolean("incoming") }
                    }
                    "invite" -> if (lifecycle == Lifecycle.State.RESUMED) invite = result
                    "leave" -> selected = ""
                }
                if (lifecycle == Lifecycle.State.RESUMED) {
                    actions.confirmFeedback()
                    if (command.success.isNotBlank()) actions.message(command.success)
                }
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) {
                if (lifecycle == Lifecycle.State.RESUMED) {
                    actions.rejectFeedback()
                    actions.message(e.message ?: "Couldn’t complete this action. Try again.")
                }
            } finally {
                busy = false
                revision++
            }
        }
    }

    val submit: (TeamCommand) -> Unit = { command ->
        if (foreground && !busy && !loadFailed) {
            if (command.confirm != null) confirmation = command else run(command)
        }
    }
    if (scanner) {
        QrScannerScreen(
            onScanned = { value ->
                if (!scanner || lifecycle != Lifecycle.State.RESUMED) return@QrScannerScreen
                scanner = false
                if (value.startsWith("unisync://team/v1/") && value.encodeToByteArray().size <= 8192) {
                    credential = value
                    roomId = ""
                } else actions.message("Scan a UniSync team invite.")
            },
            onDismiss = { scanner = false },
            modifier = modifier
        )
        return
    }

    val teams = state?.rows("teams").orEmpty()
    val rooms = state?.rows("rooms").orEmpty()
    val team = teams.find { it.teamKey == selected } ?: teams.firstOrNull()
    val enabled = foreground && !busy && !loadFailed && state != null
    LazyColumn(
        state = scroll,
        modifier = modifier.fillMaxSize().imePadding(),
        contentPadding = PaddingValues(horizontal = UniSyncSpacing.screen, vertical = 16.dp),
        verticalArrangement = Arrangement.spacedBy(UniSyncSpacing.cardGap)
    ) {
        item("controls") {
            Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                TeamNote("Share only what you send. Arrivals stay in Team Inbox until you move them to your personal clipboard.")
                Row(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalAlignment = Alignment.CenterVertically) {
                    for (tab in listOf("create", "join")) {
                        val label = if (form == tab) "Cancel" else if (tab == "create") "Create team" else "Join team"
                        OutlinedButton(
                            onClick = {
                                credential = ""
                                roomId = ""
                                form = if (form == tab) "" else tab
                            },
                            enabled = !busy && (form == tab || enabled && pending == null),
                            modifier = Modifier.weight(1f)
                        ) { Text(label) }
                    }
                    IconButton(onClick = { revision++ }, enabled = !busy) {
                        Icon(UniSyncIcons.Syncing, "Refresh teams")
                    }
                }
                if (loadFailed) Text("Couldn’t refresh teams. Tap refresh to retry.", color = MaterialTheme.colorScheme.error)
                if (busy || state == null && !loadFailed) LinearProgressIndicator(Modifier.fillMaxWidth())
            }
        }
        if (foreground) {
            items(requests, key = { "request-" + it.teamKey }) { request ->
                val id = request.getString("teamId")
                val name = (teams + rooms).find { it.teamKey == id }?.titleText ?: "Nearby team"
                TeamVerification(request, name, teams, enabled, submit)
            }
        }
        when (form) {
            "create" -> item("create") { TeamCreation(enabled && pending == null, submit) }
            "join" -> {
                item("join") {
                    TeamJoinForm(
                        state?.optString("profile").orEmpty(), credential, { credential = it },
                        rooms, roomId, { roomId = it }, { scanner = true }, enabled && pending == null, submit
                    )
                }
            }
            else -> if (team != null) {
                item("team") {
                    UniSyncCard(Modifier.fillMaxWidth()) {
                        TeamChoice("Current team", teams.associate { it.teamKey to "${it.getString("monogram")}  ·  ${it.titleText}" }, team.teamKey, !busy) {
                            selected = it
                        }
                        TeamNote("${team.getString("role")} · ${team.getInt("online")} online")
                        TeamNote(expiryText(team.optLong("expiresAt")))
                        TeamNote(listOfNotNull(
                            teamAccess[team.getString("joinPolicy")],
                            if (team.getBoolean("mesh")) "Nearby and private networks" else "Nearby only",
                            if (team.getBoolean("stealth")) "Names hidden" else null
                        ).joinToString(" · "))
                        if (team.getBoolean("canInvite")) {
                            Button({ submit(TeamCommand("invite", team.target())) }, Modifier.fillMaxWidth(), enabled) {
                                Icon(UniSyncIcons.Qr, null)
                                Text("Show invite", Modifier.padding(start = 8.dp))
                            }
                            TextButton(onClick = {
                                submit(TeamCommand("rotate", team.target(), "Invite updated. Open the invite to see the new code.",
                                    "Rotate invite", "The current code and QR on this device will stop working for ${team.titleText}.", true))
                            }, enabled = enabled) { Text("Rotate invite") }
                        }
                    }
                }
                item("policy") {
                    UniSyncCard(Modifier.fillMaxWidth()) {
                        TeamChoice("Team Inbox on this device", deliveryRules, team.getString("policy"), enabled) { policy ->
                            if (policy != team.getString("policy")) {
                                val automatic = policy != "ask_every_time"
                                submit(TeamCommand("policy", team.target().put("policy", policy), "Inbox setting saved",
                                    if (automatic) deliveryRules[policy] else null,
                                    "This setting applies to everyone in ${team.titleText}. Flagged sensitive items still require approval."))
                            }
                        }
                        TeamNote("Trusted senders bypass this rule. Flagged sensitive items always need approval.")
                    }
                }
                val members = team.rows("members")
                item("members") { SectionLabel("Members · ${members.size}") }
                items(members, key = { "${team.teamKey}-${it.teamKey}" }) { member ->
                    TeamPerson(team, member, enabled, submit)
                }
                val host = team.getString("role") == "Host"
                val canLeave = team.getBoolean("canLeaveDevice")
                item("leave") {
                    Column {
                        if (canLeave) {
                            TextButton(onClick = {
                                submit(TeamCommand("leave", team.target().put("dissolve", false), "Left team on this device",
                                    "Leave on this device",
                                    "Leave ${team.titleText} on this device? Other devices stay in the team. Unpromoted Team Inbox items here will be deleted. Personal copies stay.", true))
                            }, enabled = enabled) { Text("Leave on this device") }
                        }
                        if (host) {
                            TextButton(onClick = {
                                submit(TeamCommand("leave", team.target().put("dissolve", true), "Team dissolved",
                                    "Dissolve team",
                                    "End ${team.titleText} for everyone on all devices? Unpromoted Team Inbox items on this device will be deleted. Personal copies stay.", true))
                            }, enabled = enabled) { Text("Dissolve team", color = MaterialTheme.colorScheme.error) }
                        }
                    }
                }
            } else if (enabled && pending == null) {
                item("empty") {
                    UniSyncCard(Modifier.fillMaxWidth()) {
                        Text("No teams yet", style = MaterialTheme.typography.titleMedium)
                        TeamNote("Create a team to invite people, or join one with a code, a QR link or nearby approval.")
                    }
                }
            }
        }
    }
    if (foreground) confirmation?.let { cmd ->
        AlertDialog(
            onDismissRequest = { confirmation = null },
            title = { Text(cmd.confirm.orEmpty()) },
            text = { Text(cmd.detail) },
            confirmButton = {
                TextButton(onClick = { confirmation = null; run(cmd) }, enabled = enabled) {
                    Text(cmd.confirm.orEmpty(), color = if (cmd.destructive) MaterialTheme.colorScheme.error else MaterialTheme.colorScheme.primary)
                }
            },
            dismissButton = { TextButton(onClick = { confirmation = null }) { Text("Cancel") } },
            properties = DialogProperties(securePolicy = SecureFlagPolicy.SecureOn)
        )
    }
    if (foreground) invite?.let { data ->
        LaunchedEffect(data) {
            delay((data.getLong("expiresAt") - System.currentTimeMillis()).coerceAtLeast(0))
            invite = null
            actions.message("Invite expired. Show invite for a fresh code.")
        }
        AlertDialog(
            onDismissRequest = { invite = null },
            title = { Text(data.titleText) },
            text = {
                Column(Modifier.fillMaxWidth().verticalScroll(rememberScrollState()), horizontalAlignment = Alignment.CenterHorizontally,
                    verticalArrangement = Arrangement.spacedBy(10.dp)) {
                    Text(data.getString("code").chunked(3).joinToString(" "), style = MaterialTheme.typography.headlineLarge, fontFamily = FontFamily.Monospace)
                    QrCodeCard(content = data.getString("qr"))
                    TeamNote("Room ${data.teamKey.take(8)} · ${expiryText(data.getLong("expiresAt"))}")
                    TeamNote("Only show this to people you trust. Either invite lets someone join without approval.")
                }
            },
            confirmButton = { TextButton(onClick = { invite = null }) { Text("Done") } },
            properties = DialogProperties(securePolicy = SecureFlagPolicy.SecureOn)
        )
    }
}

@Composable
private fun TeamNote(value: String) {
    Text(value, style = MaterialTheme.typography.bodySmall, color = UniSyncTheme.colors.text.secondary)
}

@Composable
private fun TeamChoice(label: String, choices: Map<String, String>, current: String, enabled: Boolean, choose: (String) -> Unit) {
    var menuVisible by remember { mutableStateOf(false) }
    Box {
        TextButton(onClick = { menuVisible = true }, enabled = enabled, modifier = Modifier.fillMaxWidth(),
            contentPadding = PaddingValues(vertical = 6.dp)) {
            Column(Modifier.weight(1f)) {
                TeamNote(label)
                Text(choices[current].orEmpty(), style = MaterialTheme.typography.titleMedium)
            }
            Icon(UniSyncIcons.Expand, null)
        }
        DropdownMenu(menuVisible, { menuVisible = false }) {
            choices.forEach { (key, value) ->
                DropdownMenuItem(
                    text = { Text(value) },
                    onClick = { menuVisible = false; choose(key) },
                    trailingIcon = { if (key == current) Icon(UniSyncIcons.Check, "Selected") }
                )
            }
        }
    }
}

@Composable
private fun TeamCreation(enabled: Boolean, submit: (TeamCommand) -> Unit) {
    var name by remember { mutableStateOf("") }
    var monogram by remember { mutableStateOf("") }
    var lifetime by remember { mutableStateOf("session") }
    var access by remember { mutableStateOf("code_and_nearby") }
    var mesh by remember { mutableStateOf(false) }
    var stealth by remember { mutableStateOf(false) }
    UniSyncCard(Modifier.fillMaxWidth()) {
        Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
            val tooLong = name.trim().encodeToByteArray().size > 64
            Text("Create a team", style = MaterialTheme.typography.titleLarge)
            OutlinedTextField(name, { name = it }, Modifier.fillMaxWidth(), enabled, singleLine = true,
                label = { Text("Team name") }, isError = tooLong)
            if (tooLong) Text("Use up to 64 bytes for the name.", color = MaterialTheme.colorScheme.error)
            OutlinedTextField(monogram, { monogram = it.filter { c -> c in 'A'..'Z' || c in 'a'..'z' || c in '0'..'9' }.take(2).uppercase() },
                Modifier.fillMaxWidth(), enabled, singleLine = true, label = { Text("Initials (optional)") })
            TeamChoice("Duration", teamDurations, lifetime, enabled) { lifetime = it }
            TeamChoice("Who can join", teamAccess, access, enabled) {
                access = it
                if (it == "locked") stealth = false
            }
            if (access == "locked") {
                TeamNote("A locked team cannot accept new members or issue invites.")
            } else {
                Row(verticalAlignment = Alignment.CenterVertically) {
                    Text("Hide team and host names on the network", Modifier.weight(1f))
                    Switch(stealth, { stealth = it }, enabled = enabled)
                }
                TeamNote("Anyone with the current code or QR can join without approval.")
            }
            Row(verticalAlignment = Alignment.CenterVertically) {
                Text("Also allow connections over a private network", Modifier.weight(1f))
                Switch(mesh, { mesh = it }, enabled = enabled)
            }
            Button(onClick = {
                val args = JSONObject().put("name", name.trim()).put("monogram", monogram)
                    .put("ttl", lifetime).put("joinPolicy", access).put("mesh", mesh).put("stealth", stealth)
                submit(TeamCommand("create", args, "Team created"))
            }, enabled = enabled && name.isNotBlank() && !tooLong, modifier = Modifier.fillMaxWidth()) {
                Text("Create team")
            }
        }
    }
}

@Composable
private fun TeamJoinForm(
    profile: String, credential: String, edit: (String) -> Unit,
    rooms: List<JSONObject>, roomId: String, select: (String) -> Unit,
    scan: () -> Unit, enabled: Boolean, submit: (TeamCommand) -> Unit
) {
    UniSyncCard(Modifier.fillMaxWidth()) {
        Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
            Text("Join a team", style = MaterialTheme.typography.titleLarge)
            TeamNote("You’ll share your name ($profile) and device with the team. Use invites only from hosts you trust.")
            val isLink = credential.trim().startsWith("unisync://team/v1/")
            val selectedRoom = if (roomId.isEmpty()) rooms.singleOrNull() else rooms.find { it.teamKey == roomId }
            var tooLong by remember { mutableStateOf(false) }
            OutlinedTextField(
                credential, {
                    tooLong = it.encodeToByteArray().size > 8192
                    edit(if (tooLong) "" else it)
                }, Modifier.fillMaxWidth(), enabled,
                singleLine = true, isError = tooLong, label = { Text(if (isLink) "Team QR link ready" else "6-digit code or QR link") },
                keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Password),
                visualTransformation = PasswordVisualTransformation(),
                trailingIcon = { if (credential.isNotEmpty()) IconButton({ edit("") }) { Icon(UniSyncIcons.Close, "Clear invite") } }
            )
            if (tooLong) Text("Invite too long. Enter a code or scan the QR again.", color = MaterialTheme.colorScheme.error)
            OutlinedButton({ tooLong = false; scan() }, Modifier.fillMaxWidth(), enabled) {
                Icon(UniSyncIcons.QrScanner, null)
                Text("Scan team QR", Modifier.padding(start = 8.dp))
            }
            if (!isLink && (rooms.isNotEmpty() || roomId.isNotEmpty())) {
                val options = linkedMapOf("" to if (rooms.size == 1) rooms.first().titleText else "Choose a room")
                rooms.forEach { options[it.teamKey] = "${it.titleText} · ${it.teamKey.take(8)}" }
                if (!options.containsKey(roomId)) options[roomId] = "Room unavailable"
                TeamChoice("Room for this code", options, roomId, enabled, select)
            }
            Button(onClick = {
                val args = JSONObject().put("credential", credential.trim())
                if (!isLink) args.put("id", selectedRoom?.teamKey ?: return@Button)
                submit(TeamCommand("join", args, "Joined team"))
            }, enabled = enabled && credential.isNotBlank() && !tooLong && (isLink || selectedRoom != null), modifier = Modifier.fillMaxWidth()) {
                Text("Join team")
            }
        }
    }
    SectionLabel("Nearby rooms")
    if (rooms.isEmpty()) TeamNote("No rooms found yet. Connect to the host’s network or scan their QR code.")
    rooms.forEach { room ->
        UniSyncCard(Modifier.fillMaxWidth()) {
            Text(room.titleText, style = MaterialTheme.typography.titleMedium)
            TeamNote(listOf(room.getString("host"), room.teamKey.take(8)).filter(String::isNotEmpty).joinToString(" · "))
            if (room.getBoolean("nearby")) {
                OutlinedButton(onClick = {
                    submit(TeamCommand("nearby", JSONObject().put("id", room.teamKey), confirm = "Request access",
                        detail = "Send your name and device to ${room.titleText}? Compare the verification code with the host in person."))
                }, enabled = enabled) { Text("Ask host to join") }
            } else TeamNote("Invite code or QR required")
        }
    }
}

@Composable
private fun TeamVerification(p: JSONObject, team: String, teams: List<JSONObject>, enabled: Boolean, submit: (TeamCommand) -> Unit) {
    val incoming = p.getBoolean("incoming")
    val device = "${p.getString("device")} · ${p.getString("platform")}"
    val code = p.getString("code")
    UniSyncCard(Modifier.fillMaxWidth(), borderColor = UniSyncTheme.colors.accent.border) {
        Text(if (incoming) "Join request · $team" else "Waiting for $team", style = MaterialTheme.typography.titleMedium)
        Text(if (incoming) "${p.titleText} · $device" else device)
        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(12.dp)) {
            val tiles = p.rows("tiles")
            Column(Modifier.clearAndSetSemantics {
                contentDescription = tiles.joinToString(", ") { it.getString("description") }
            }, verticalArrangement = Arrangement.spacedBy(3.dp)) {
                tiles.chunked(2).forEach { pair ->
                    Row(horizontalArrangement = Arrangement.spacedBy(3.dp)) {
                        pair.forEach { tile ->
                            val background = Color(android.graphics.Color.parseColor(tile.getString("background")))
                            Box(Modifier.size(24.dp).background(background, RoundedCornerShape(5.dp)), contentAlignment = Alignment.Center) {
                                Text(tile.getString("glyph"), color = if (tile.getBoolean("lightInk")) Color.White else Color.Black,
                                    fontSize = 14.sp, lineHeight = 16.sp, maxLines = 1)
                            }
                        }
                    }
                }
            }
            Text(code, style = MaterialTheme.typography.headlineLarge, fontFamily = FontFamily.Monospace)
        }
        TeamNote("Compare the six digits on both screens. Decline if they differ.")
        if (!incoming) {
            TextButton(onClick = {
                submit(TeamCommand("cancelRequest", JSONObject().put("requestId", p.teamKey), "Request cancelled"))
            }, enabled = enabled) { Text("Cancel request") }
        }
        if (incoming) {
            val choose = p.getString("teamId") == "0".repeat(32)
            fun response(yes: Boolean) = JSONObject().put("id", p.getString("teamId")).put("chooseCircle", choose)
                .put("requestId", p.teamKey).put("approve", yes).put("code", code)
            Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                TextButton({ submit(TeamCommand("respond", response(false), "Request declined")) }, enabled = enabled) { Text("Decline") }
                if (!choose) Button(onClick = {
                    submit(TeamCommand("respond", response(true), "Device added", "Codes match",
                        "Only admit ${p.titleText} to $team if their device shows $code."))
                }, enabled = enabled) { Text("Review request") }
            }
            if (choose) {
                var newName by remember(p.teamKey) { mutableStateOf("") }
                val trimmed = newName.trim()
                TeamNote("Choose a circle or create a new one. Your clipboard history stays private.")
                teams.filter { it.getBoolean("canInvite") && it.getString("joinPolicy") == "code_and_nearby" }.forEach { circle ->
                    Button(onClick = {
                        submit(TeamCommand("respond", response(true).put("id", circle.teamKey), "Device added",
                            "Compare codes", "Only add this device to ${circle.titleText} if it shows $code."))
                    }, enabled = enabled) { Text("Add to ${circle.titleText}") }
                }
                OutlinedTextField(newName, { newName = it }, Modifier.fillMaxWidth(), enabled,
                    singleLine = true, label = { Text("New circle name") },
                    isError = trimmed.encodeToByteArray().size > 64)
                Button(onClick = {
                    submit(TeamCommand("respond", response(true).put("newCircleName", trimmed),
                        "Circle created and device added", "Compare codes",
                        "Only add ${p.titleText} to $trimmed if their device shows $code."))
                }, enabled = enabled && trimmed.isNotEmpty() && trimmed.encodeToByteArray().size <= 64) {
                    Text("Create and add")
                }
            }
        }
    }
}

@Composable
private fun TeamPerson(team: JSONObject, member: JSONObject, enabled: Boolean, submit: (TeamCommand) -> Unit) {
    var expanded by remember { mutableStateOf(false) }
    val devices = member.rows("devices")
    val self = member.getBoolean("isSelf")
    val trusted = member.getBoolean("trusted")
    val name = member.titleText
    fun target() = team.target().put("userId", member.teamKey)
    UniSyncCard(Modifier.fillMaxWidth()) {
        Row(Modifier.fillMaxWidth().clickable { expanded = !expanded }, verticalAlignment = Alignment.CenterVertically) {
            Column(Modifier.weight(1f)) {
                Text(if (self) "$name (you)" else name, style = MaterialTheme.typography.titleMedium)
                TeamNote("${member.getString("role")} · ${member.getString("fingerprint")}")
                if (trusted) TeamNote("Trusted sender")
            }
            val count = devices.count { it.getBoolean("online") }
            UniSyncPill("$count/${devices.size} online", style = if (count > 0) PillStyle.SUCCESS else PillStyle.NEUTRAL)
            Icon(UniSyncIcons.Expand, if (expanded) "Collapse" else "Show devices", Modifier.padding(start = 4.dp))
        }
        if (expanded) {
            devices.forEach { device ->
                HorizontalDivider(Modifier.padding(vertical = 8.dp))
                Text(device.titleText, style = MaterialTheme.typography.bodyMedium)
                val status = if (device.getBoolean("isSelf")) "This device" else if (device.getBoolean("online")) "Online" else "Offline"
                TeamNote("${device.getString("platform")} · $status")
                if (device.getBoolean("canRevoke")) {
                    TextButton(onClick = {
                        val args = target().put("scope", "device").put("deviceId", device.teamKey)
                        submit(TeamCommand("revoke", args, "Device revoked", "Revoke device",
                            "Remove ${device.titleText} (${device.teamKey.take(8)}) belonging to $name from ${team.titleText}? They will lose access to this circle.", true))
                    }, enabled = enabled) { Text("Revoke device", color = MaterialTheme.colorScheme.error) }
                }
            }
            if (!self) {
                HorizontalDivider(Modifier.padding(vertical = 8.dp))
                Row(verticalAlignment = Alignment.CenterVertically) {
                    Text("Auto-accept from this sender", Modifier.weight(1f))
                    Switch(trusted, { value ->
                        submit(TeamCommand("sender", target().put("trusted", value), "Sender setting saved",
                            if (value) "Trust sender" else null,
                            "Automatically receive transfers of any size from $name in ${team.titleText}. Flagged sensitive items still require approval."))
                    }, enabled = enabled)
                }
            }
            if (member.getBoolean("canRevoke")) {
                TextButton(onClick = {
                    submit(TeamCommand("revoke", target().put("scope", "person"), "Member revoked", "Revoke member",
                        "Remove $name (${member.getString("fingerprint")}) and all their devices from ${team.titleText}? They will lose access to this circle.", true))
                }, enabled = enabled) { Text("Revoke member", color = MaterialTheme.colorScheme.error) }
            }
        }
    }
}
