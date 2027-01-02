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
import androidx.compose.foundation.layout.sizeIn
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
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.window.DialogProperties
import androidx.compose.ui.window.SecureFlagPolicy
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.lifecycle.compose.currentStateAsState
import androidx.lifecycle.viewmodel.compose.viewModel
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.delay
import kotlinx.coroutines.isActive
import org.json.JSONObject
import org.unisync.android.clipboard.writeTextClip
import org.unisync.android.ui.components.SwitchRow
import org.unisync.android.ui.state.shareText
import org.unisync.android.nativebridge.UniSyncBridge
import org.unisync.android.ui.components.asHeading
import org.unisync.android.ui.components.announced
import org.unisync.android.ui.components.ConfirmDialog
import org.unisync.android.ui.components.PillStyle
import org.unisync.android.ui.components.QrCodeCard
import org.unisync.android.ui.components.SectionLabel
import org.unisync.android.ui.components.UniSyncCard
import org.unisync.android.ui.components.UniSyncIcons
import org.unisync.android.ui.components.UniSyncPill
import org.unisync.android.ui.state.ClipActions
import org.unisync.android.ui.state.platformLabel
import org.unisync.android.ui.theme.UniSyncSpacing
import org.unisync.android.ui.theme.UniSyncTheme
import java.text.DateFormat
import java.util.Date

private val teamDurations = TeamPolicyCatalog.durations
private val teamAccess = TeamPolicyCatalog.joinPolicies
private val deliveryRules = TeamPolicyCatalog.deliveryRules

private fun JSONObject.rows(key: String): List<JSONObject> {
    val array = optJSONArray(key) ?: return emptyList()
    return List(array.length()) { array.getJSONObject(it) }
}

private val JSONObject.titleText get() = getString("name")
private val JSONObject.roomName get() =
    if (titleText == "Private room · ${teamKey.take(8)}") "Private team" else titleText
private fun JSONObject.target() = JSONObject().put("id", teamKey).put("epoch", getLong("epoch"))
private fun expiryText(ms: Long) = if (ms > 0) {
    "Expires " + DateFormat.getDateTimeInstance(DateFormat.SHORT, DateFormat.SHORT).format(Date(ms))
} else "Until closed"

@Composable
internal fun TeamsScreen(actions: ClipActions, modifier: Modifier = Modifier) {
    val context = LocalContext.current
    val model = viewModel<TeamsScreenModel>()
    val lifecycle = LocalLifecycleOwner.current.lifecycle
    val lifecycleState by lifecycle.currentStateAsState()
    val scroll = rememberLazyListState()
    var state by remember { mutableStateOf<JSONObject?>(null) }
    var form by rememberSaveable { mutableStateOf("") }
    var joinPath by rememberSaveable { mutableStateOf("invite") }
    var focusInvite by remember { mutableStateOf(false) }
    var nearbyTarget by remember { mutableStateOf<TeamJoinEntry.NearbyDevice?>(null) }
    var loadFailed by remember { mutableStateOf(false) }
    var refreshed by remember { mutableStateOf(false) }
    var confirmation by remember { mutableStateOf<TeamCommand?>(null) }
    // Invitations and user-entered credentials are never persisted in saved instance state.
    var invite by remember { mutableStateOf<JSONObject?>(null) }
    var credential by remember { mutableStateOf("") }
    var roomId by remember { mutableStateOf("") }
    var scanner by remember { mutableStateOf(false) }
    val foreground = lifecycleState == Lifecycle.State.RESUMED
    val busy = model.busy
    val revision = model.revision
    val stateVersion by UniSyncBridge.stateVersion.collectAsStateWithLifecycle()
    var requests by remember { mutableStateOf(emptyList<JSONObject>()) }
    val pending = requests.firstOrNull { !it.getBoolean("incoming") }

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

    val entry = model.joinEntry
    LaunchedEffect(lifecycleState, entry) {
        if (lifecycleState < Lifecycle.State.STARTED) scanner = false
        if (!foreground) {
            refreshed = false
            invite = null
            credential = ""
            confirmation = null
            return@LaunchedEffect
        }
        if (entry == null || lifecycle.currentState != Lifecycle.State.RESUMED) return@LaunchedEffect
        form = "join"
        credential = (entry as? TeamJoinEntry.Invite)?.credential.orEmpty()
        nearbyTarget = entry as? TeamJoinEntry.NearbyDevice
        joinPath = if (nearbyTarget == null) "invite" else "nearby"
        roomId = ""
        scanner = false
        focusInvite = false
        scroll.requestScrollToItem(0)
        model.consumeJoin(entry)
    }
    val feedback = model.feedback
    LaunchedEffect(foreground, feedback) {
        if (!foreground || feedback == null) return@LaunchedEffect
        model.takeFeedback()
        if (feedback.success) actions.confirmFeedback() else actions.rejectFeedback()
        if (feedback.text.isNotBlank()) actions.message(feedback.text)
    }
    LaunchedEffect(foreground, busy, revision, stateVersion) {
        if (!foreground || busy) return@LaunchedEffect
        while (isActive) {
            try {
                val result = teamsCall("state")
                if (revision != model.revision || model.busy || lifecycle.currentState != Lifecycle.State.RESUMED) {
                    return@LaunchedEffect
                }
                val prompts = result.rows("requests")
                val outgoingId = prompts.firstOrNull { !it.getBoolean("incoming") }?.teamKey
                val receipt = result.optJSONObject("lastJoinedRequest")?.let {
                    TeamJoinReceipt(it.getString("requestId"), it.getString("teamId"))
                }
                val teams = result.rows("teams")
                val activeTeamIds = teams.map { it.teamKey }.toSet()
                val joined = model.reconcile(outgoingId, receipt, activeTeamIds)
                if (joined != null) {
                    form = ""
                    credential = ""
                    roomId = ""
                    scanner = false
                }
                if (invite != null && teams.none { it.teamKey == invite?.teamKey && it.getBoolean("canInvite") }) {
                    invite = null
                }
                val completedRequestId = receipt?.takeIf {
                    it.teamId != HOST_CHOOSES_TEAM && it.teamId in activeTeamIds
                }?.requestId
                requests = prompts.filterNot { !it.getBoolean("incoming") && it.teamKey == completedRequestId }
                confirmation?.takeIf { it.operation == "respond" }?.let { response ->
                    if (requests.none {
                            it.teamKey == response.args.getString("requestId") &&
                                it.getString("code") == response.args.getString("code")
                        }) confirmation = null
                }
                state = result
                refreshed = true
                loadFailed = false
            } catch (e: CancellationException) {
                throw e
            } catch (_: Exception) {
                if (revision == model.revision && !model.busy) {
                    invite = null
                    confirmation = null
                    requests = emptyList()
                    loadFailed = true
                }
            }
            delay(if (requests.any { !it.getBoolean("incoming") } || form == "join") 1500L else 3000L)
        }
    }
    LaunchedEffect(pending?.teamKey, model.selected) {
        scroll.requestScrollToItem(0)
    }

    fun run(command: TeamCommand) {
        if (lifecycle.currentState != Lifecycle.State.RESUMED || model.busy || !refreshed || loadFailed) return
        refreshed = false
        model.run(command) { result ->
            val closeForm = command.operation in setOf("create", "join", "nearby") ||
                command.operation == "respond" && command.args.getBoolean("approve")
            if (closeForm) {
                form = ""
                credential = ""
                roomId = ""
            }
            if (command.operation == "invite" && lifecycle.currentState == Lifecycle.State.RESUMED) invite = result
        }
    }

    val submit: (TeamCommand) -> Unit = { command ->
        if (lifecycle.currentState == Lifecycle.State.RESUMED && !model.busy && refreshed && !loadFailed) {
            if (command.confirm != null) confirmation = command else run(command)
        }
    }
    if (scanner) {
        QrScannerScreen(
            onScanned = { value ->
                if (!scanner || lifecycle.currentState != Lifecycle.State.RESUMED) return@QrScannerScreen
                scanner = false
                val link = teamInviteLink(value)
                if (link != null) {
                    credential = link
                    roomId = ""
                    joinPath = "invite"
                } else actions.message("Scan a UniSync team invite.")
            },
            onDismiss = { scanner = false },
            modifier = modifier,
            teamInvite = true,
            onPasteLink = {
                scanner = false
                credential = ""
                roomId = ""
                joinPath = "invite"
                focusInvite = true
            }
        )
        return
    }

    val teams = state?.rows("teams").orEmpty()
    val rooms = state?.rows("rooms").orEmpty()
    val devices = state?.rows("nearbyDevices").orEmpty()
    val team = teams.find { it.teamKey == model.selected } ?: teams.firstOrNull()
    val enabled = foreground && !busy && !loadFailed && refreshed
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
                                nearbyTarget = null
                                joinPath = "invite"
                                form = if (form == tab) "" else tab
                            },
                            enabled = !busy && (form == tab || enabled && pending == null),
                            modifier = Modifier.weight(1f)
                        ) { Text(label) }
                    }
                    IconButton(onClick = model::refresh, enabled = !busy) {
                        Icon(UniSyncIcons.Syncing, "Refresh teams")
                    }
                }
                if (loadFailed) Text("Couldn’t refresh teams. Tap refresh to retry.", color = MaterialTheme.colorScheme.error)
                if (foreground && !refreshed && !loadFailed) LinearProgressIndicator(Modifier.fillMaxWidth())
            }
        }
        if (foreground && refreshed && !loadFailed) {
            items(requests, key = { "request-" + it.teamKey }) { request ->
                val id = request.getString("teamId")
                val name = teams.find { it.teamKey == id }?.titleText ?: rooms.find { it.teamKey == id }?.roomName
                val peer = devices.find { it.teamKey == request.optString("peerDeviceId") }
                TeamVerification(request, name, peer, teams, enabled, submit)
            }
        }
        when (form) {
            "create" -> item("create") { TeamCreation(enabled && pending == null, submit) }
            "join" -> {
                item("join") {
                    TeamJoinForm(
                        state?.optString("profile").orEmpty(), credential, { credential = it },
                        devices, rooms, roomId, { roomId = it }, { scanner = true },
                        path = joinPath, setPath = { joinPath = it },
                        focusInvite = focusInvite, onInviteFocused = { focusInvite = false },
                        nearbyTarget = nearbyTarget,
                        disabledReason = when {
                            pending != null -> "Cancel the pending request or wait for the team owner to respond."
                            loadFailed -> "Refresh teams before joining."
                            busy -> "Wait for the current team action to finish."
                            !enabled -> "Wait for team information to load."
                            else -> null
                        },
                        submit = submit
                    )
                }
            }
            else -> if (team != null) {
                item("team") {
                    UniSyncCard(Modifier.fillMaxWidth()) {
                        TeamChoice("Current team", teams.associate { it.teamKey to "${it.getString("monogram")}  ·  ${it.titleText}" }, team.teamKey, !busy) {
                            model.select(it)
                        }
                        TeamNote("${teamRoleLabel(team.getString("role"))} · ${team.getInt("online")} online")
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
                            TeamPolicyCatalog.policyCommand(
                                teamId = team.teamKey,
                                teamName = team.titleText,
                                epoch = team.getLong("epoch"),
                                currentPolicy = team.getString("policy"),
                                nextPolicy = policy
                            )?.let(submit)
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
                            }, enabled = enabled) { Text("Leave on this device", color = MaterialTheme.colorScheme.error) }
                        }
                        if (host) {
                            TextButton(onClick = {
                                submit(TeamCommand("leave", team.target().put("dissolve", true), "Team closed",
                                    "Close this team",
                                    "Close ${team.titleText} for everyone on all devices? Unpromoted Team Inbox items on this device will be deleted. Personal copies stay.", true))
                            }, enabled = enabled) { Text("Close this team", color = MaterialTheme.colorScheme.error) }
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
        ConfirmDialog(
            title = cmd.confirm.orEmpty(),
            text = cmd.detail,
            confirmLabel = cmd.confirm.orEmpty(),
            destructive = cmd.destructive,
            enabled = enabled,
            onDismiss = { confirmation = null },
            onConfirm = { run(cmd) },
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
                    QrCodeCard(content = data.getString("qr"), description = "Team invite QR code")
                    TeamNote(expiryText(data.getLong("expiresAt")))
                    TeamNote("Share only with people you trust. Anyone with this code, QR or link can join without approval.")
                    OutlinedButton(onClick = {
                        if (data.getLong("expiresAt") > System.currentTimeMillis()) {
                            context.writeTextClip("UniSync team invite", data.getString("qr"), sensitive = true)
                            actions.message("Team invite link copied")
                        }
                    }, modifier = Modifier.fillMaxWidth()) { Text("Copy invite link") }
                    OutlinedButton(onClick = {
                        if (data.getLong("expiresAt") > System.currentTimeMillis() &&
                            runCatching { shareText(context, data.getString("qr")) }.isFailure
                        ) {
                            actions.message("Couldn’t share the invite. Copy the invite link instead.")
                        }
                    }, modifier = Modifier.fillMaxWidth()) { Text("Share") }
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
internal fun TeamCreation(enabled: Boolean, submit: (TeamCommand) -> Unit) {
    var name by rememberSaveable { mutableStateOf("") }
    var monogram by rememberSaveable { mutableStateOf("") }
    var lifetime by rememberSaveable { mutableStateOf("session") }
    var access by rememberSaveable { mutableStateOf("code_and_nearby") }
    var mesh by rememberSaveable { mutableStateOf(false) }
    var stealth by rememberSaveable { mutableStateOf(false) }
    var advanced by rememberSaveable { mutableStateOf(false) }
    UniSyncCard(Modifier.fillMaxWidth()) {
        Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
            val tooLong = name.trim().encodeToByteArray().size > 64
            Text("Create a team", Modifier.asHeading(), style = MaterialTheme.typography.titleLarge)
            OutlinedTextField(name, { name = it }, Modifier.fillMaxWidth(), enabled, singleLine = true,
                label = { Text("Team name") },
                isError = tooLong,
                supportingText = if (tooLong) {
                    { Text("That name is too long. Shorten it to continue.", Modifier.announced()) }
                } else null)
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
                TeamNote("Anyone with the current code or QR can join without approval.")
            }
            TextButton(
                onClick = { advanced = !advanced },
                modifier = Modifier.semantics { stateDescription = if (advanced) "Expanded" else "Collapsed" }
            ) {
                Text("Advanced")
                Icon(if (advanced) UniSyncIcons.ExpandUp else UniSyncIcons.Expand, null)
            }
            if (advanced) {
                if (access != "locked") {
                    SwitchRow("Hide team and owner names on the network", stealth, { stealth = it }, enabled = enabled)
                }
                SwitchRow("Also allow connections over a private network", mesh, { mesh = it }, enabled = enabled)
            }
            Button(onClick = {
                val args = TeamPolicyCatalog.createTeamArgs(name, monogram, lifetime, access, mesh, stealth)
                submit(TeamCommand("create", args, "Team created"))
            }, enabled = enabled && name.isNotBlank() && !tooLong, modifier = Modifier.fillMaxWidth()) {
                Text("Create team")
            }
        }
    }
}

@Composable
private fun TeamJoinForm(
    profile: String,
    credential: String,
    edit: (String) -> Unit,
    devices: List<JSONObject>,
    rooms: List<JSONObject>,
    roomId: String,
    select: (String) -> Unit,
    scan: () -> Unit,
    path: String,
    setPath: (String) -> Unit,
    focusInvite: Boolean,
    onInviteFocused: () -> Unit,
    nearbyTarget: TeamJoinEntry.NearbyDevice?,
    disabledReason: String?,
    submit: (TeamCommand) -> Unit
) {
    val enabled = disabledReason == null
    val roomLabels = rooms.map { room ->
        listOf(room.roomName, room.optString("host")).filter(String::isNotBlank).joinToString(" · ")
    }
    val labelCounts = roomLabels.groupingBy { it }.eachCount()
    val roomOptions = rooms.mapIndexed { index, room ->
        val label = roomLabels[index]
        room.teamKey to if (labelCounts.getValue(label) > 1) "$label (${index + 1})" else label
    }.toMap()

    TeamNote("You’ll share your name ($profile) and device with the team. Use invites only from owners you trust.")
    OutlinedButton(scan, Modifier.fillMaxWidth(), enabled) {
        Icon(UniSyncIcons.QrScanner, null)
        Text("Scan team QR", Modifier.padding(start = 8.dp))
    }
    TeamChoice("Other ways to join", mapOf("invite" to "Enter code or link", "nearby" to "Find nearby"), path, true, setPath)
    disabledReason?.let { TeamNote(it) }

    if (path == "nearby") {
        SectionLabel("Nearby devices")
        TeamNote("Keep UniSync open on both devices and connect them to the same network.")
        nearbyTarget?.let { TeamNote("From your pairing request: ${it.name} · ${platformLabel(it.platform)}. Verify the device before sending a request.") }
        if (devices.isEmpty() && enabled) TeamNote("No nearby devices found yet.")
        devices.sortedByDescending {
            nearbyTarget?.matches(it.titleText, it.optString("platform")) == true
        }.forEach { device ->
            val name = device.titleText.ifBlank { "Nearby device" }
            UniSyncCard(Modifier.fillMaxWidth()) {
                Text(name, style = MaterialTheme.typography.titleMedium)
                TeamNote(platformLabel(device.optString("platform")))
                OutlinedButton(onClick = {
                    submit(TeamCommand("nearby", JSONObject().put("deviceId", device.teamKey),
                        confirm = "Send team request",
                        detail = "Share your name and device name with $name? Compare the six-digit code on both screens. Your personal clipboard history stays private."))
                }, enabled = enabled) { Text("Ask to join") }
            }
        }
        SectionLabel("Nearby teams")
        if (rooms.isEmpty() && enabled) TeamNote("No teams found nearby. Connect to the team owner’s network or scan their QR code.")
        rooms.forEach { room ->
            UniSyncCard(Modifier.fillMaxWidth()) {
                Text(roomOptions.getValue(room.teamKey), style = MaterialTheme.typography.titleMedium)
                if (room.getBoolean("nearby")) {
                    OutlinedButton(onClick = {
                        submit(TeamCommand("nearby", JSONObject().put("id", room.teamKey), confirm = "Request access",
                            detail = "Send your name and device to ${room.roomName}? Compare the six-digit code with the team owner in person. Your personal clipboard history stays private."))
                    }, enabled = enabled) { Text("Ask to join team") }
                } else TeamNote("Invite code or QR required")
            }
        }
        return
    }

    UniSyncCard(Modifier.fillMaxWidth()) {
        Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
            Text("Use an invite", Modifier.asHeading(), style = MaterialTheme.typography.titleLarge)
            TeamNote("For a six-digit code, connect to the same network as the team owner. Invites clear when you leave this screen or switch apps.")
            val isLink = teamInviteLink(credential) != null
            val selectedRoom = if (roomId.isEmpty()) rooms.singleOrNull() else rooms.find { it.teamKey == roomId }
            var tooLong by remember { mutableStateOf(false) }
            val requester = remember { FocusRequester() }
            val problem = if (tooLong) "Invite too long. Enter a code or scan the QR again."
                else teamInviteProblem(credential, selectedRoom != null)
            LaunchedEffect(focusInvite, enabled, isLink) {
                if (focusInvite && enabled && !isLink) {
                    requester.requestFocus()
                    onInviteFocused()
                }
            }
            OutlinedTextField(
                if (isLink) "" else credential,
                { value ->
                    tooLong = value.encodeToByteArray().size > 8192
                    edit(if (tooLong) "" else value)
                },
                Modifier.fillMaxWidth().focusRequester(requester),
                enabled = enabled,
                singleLine = true,
                isError = tooLong,
                label = { Text(if (isLink) "Team QR link ready" else "6-digit code or QR link") },
                keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Text),
                readOnly = isLink,
                trailingIcon = {
                    if (credential.isNotEmpty()) IconButton({ edit(""); tooLong = false }) { Icon(UniSyncIcons.Close, "Clear invite") }
                }
            )
            if (!isLink && rooms.size == 1 && selectedRoom != null) {
                TeamNote("Team for this code: ${roomOptions.getValue(selectedRoom.teamKey)}")
            } else if (!isLink && (rooms.isNotEmpty() || roomId.isNotEmpty())) {
                val options = linkedMapOf("" to "Choose a team")
                options.putAll(roomOptions)
                if (!options.containsKey(roomId)) options[roomId] = "Team unavailable"
                TeamChoice("Team for this code", options, roomId, enabled, select)
            }
            problem?.let { TeamNote(it) }
            Button(onClick = {
                val args = JSONObject().put("credential", credential.trim())
                if (!isLink) args.put("id", selectedRoom?.teamKey ?: return@Button)
                submit(TeamCommand("join", args, "Joined team"))
            }, enabled = enabled && problem == null, modifier = Modifier.fillMaxWidth()) {
                Text("Join team")
            }
        }
    }
}

@Composable
private fun TeamVerification(
    p: JSONObject, teamName: String?, peer: JSONObject?, teams: List<JSONObject>,
    enabled: Boolean, submit: (TeamCommand) -> Unit
) {
    val incoming = p.getBoolean("incoming")
    val deviceName = p.optString("device").ifBlank { peer?.titleText.orEmpty().ifBlank { "Nearby device" } }
    val platform = p.optString("platform").ifBlank { peer?.optString("platform").orEmpty() }
    val device = "$deviceName · ${platformLabel(platform)}"
    val teamId = p.getString("teamId")
    val choose = teamId == HOST_CHOOSES_TEAM
    val team = teamName ?: "nearby team"
    val code = p.getString("code")
    UniSyncCard(Modifier.fillMaxWidth(), borderColor = UniSyncTheme.colors.accent.border) {
        Text(when {
            incoming && choose -> "Nearby team request"
            incoming -> "Join request · $team"
            choose -> "Waiting for approval"
            else -> "Waiting for $team"
        }, style = MaterialTheme.typography.titleMedium)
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
                            Box(Modifier.sizeIn(minWidth = 24.dp, minHeight = 24.dp)
                                .background(background, RoundedCornerShape(8.dp)).padding(3.dp),
                                contentAlignment = Alignment.Center) {
                                Text(tile.getString("glyph"), color = if (tile.getBoolean("lightInk")) Color.White else Color.Black,
                                    fontSize = 14.sp, lineHeight = 16.sp, maxLines = 1)
                            }
                        }
                    }
                }
            }
            Text(code, style = MaterialTheme.typography.headlineLarge, fontFamily = FontFamily.Monospace)
        }
        TeamNote(if (incoming) "Compare the six digits on both screens. Decline if they differ."
            else "Ask the other person to open Team and compare codes. Cancel if their code differs.")
        TeamNote("Personal clipboard history stays private.")
        if (!incoming) {
            TextButton(onClick = {
                submit(TeamCommand("cancelRequest", JSONObject().put("requestId", p.teamKey), "Request cancelled"))
            }, enabled = enabled) { Text("Cancel request") }
        }
        if (incoming) {
            fun response(yes: Boolean) = JSONObject().put("id", teamId).put("chooseCircle", choose)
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
                TeamNote("Choose a team or create one for this person.")
                teams.filter { it.getBoolean("canInvite") && it.getString("joinPolicy") == "code_and_nearby" }.forEach { circle ->
                    Button(onClick = {
                        submit(TeamCommand("respond", response(true).put("id", circle.teamKey), "Device added",
                            "Compare codes", "Only add this device to ${circle.titleText} if it shows $code."))
                    }, enabled = enabled) { Text("Add to ${circle.titleText}") }
                }
                OutlinedTextField(newName, { newName = it }, Modifier.fillMaxWidth(), enabled,
                    singleLine = true, label = { Text("New team name") },
                    isError = trimmed.encodeToByteArray().size > 64)
                Button(onClick = {
                    submit(TeamCommand("respond", response(true).put("newCircleName", trimmed),
                        "Team created and device added", "Compare codes",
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
                TeamNote("${teamRoleLabel(member.getString("role"))} · ${member.getString("fingerprint")}")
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
                            "Remove ${device.titleText} belonging to $name from ${team.titleText}? They will lose access to this team.", true))
                    }, enabled = enabled) { Text("Revoke device", color = MaterialTheme.colorScheme.error) }
                }
            }
            if (!self) {
                HorizontalDivider(Modifier.padding(vertical = 8.dp))
                SwitchRow("Auto-accept from this sender", trusted, { value ->
                    submit(TeamCommand("sender", target().put("trusted", value), "Sender setting saved",
                        if (value) "Trust sender" else null,
                        "Automatically receive transfers of any size from $name in ${team.titleText}. Flagged sensitive items still require approval."))
                }, enabled = enabled)
            }
            if (member.getBoolean("canRevoke")) {
                TextButton(onClick = {
                    submit(TeamCommand("revoke", target().put("scope", "person"), "Member revoked", "Revoke member",
                        "Remove $name (${member.getString("fingerprint")}) and all their devices from ${team.titleText}? They will lose access to this team.", true))
                }, enabled = enabled) { Text("Revoke member", color = MaterialTheme.colorScheme.error) }
            }
        }
    }
}
