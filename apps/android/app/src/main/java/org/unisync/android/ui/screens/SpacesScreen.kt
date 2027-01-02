package org.unisync.android.ui.screens

import android.widget.Toast
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.pulltorefresh.PullToRefreshBox
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.json.JSONObject
import org.unisync.android.nativebridge.UniSyncBridge
import org.unisync.android.ui.components.ConfirmDialog
import org.unisync.android.ui.components.ClipActionGroup
import org.unisync.android.ui.components.ClipActionRow
import org.unisync.android.ui.components.PillStyle
import org.unisync.android.ui.components.SegmentedControl
import org.unisync.android.ui.components.SettingRow
import org.unisync.android.ui.components.SettingsDivider
import org.unisync.android.ui.components.SettingsGroup
import org.unisync.android.ui.components.UniSyncIcons
import org.unisync.android.ui.components.UniSyncPill
import org.unisync.android.ui.components.UniSyncSwitch
import org.unisync.android.ui.components.uniSyncFieldColors
import org.unisync.android.ui.state.ClipActions
import org.unisync.android.ui.state.absoluteTime
import org.unisync.android.ui.theme.UniSyncSpacing
import org.unisync.android.ui.theme.UniSyncTheme

internal enum class MatchKind(val key: String, val title: String, val hint: String) {
    APP("app_id", "App or capture source", "Try Android Share, Quick Tile or UniSync keyboard. Android* matches any source starting with Android."),
    DOMAIN("domain", "Domain", "example.org also matches its subdomains. Applies to copied links and code domain hints."),
    SCHEDULE("schedule", "Schedule", "Use mon-fri 09:00-17:30 or 22:00-06:00. Times are in this device’s time zone."),
    PROFILE("browser_profile", "Browser profile", "Android captures don’t include a browser profile. This rule will stay inactive here."),
    WIFI("wifi_ssid", "Wi-Fi name", "Android captures don’t include the network name. This rule will stay inactive here."),
    FOCUS("os_focus", "Focus mode", "Android captures do not include a focus mode. This rule will stay inactive here."),
    UNKNOWN("", "Unsupported rule", "Update UniSync to edit this rule.");

    val supportedOnAndroid: Boolean get() = this == APP || this == DOMAIN || this == SCHEDULE
}

internal const val WORK_SAFE_LABEL = "Work Safe"
internal const val SPACE_VIEW_LABEL = "History view and new captures"
internal const val DEVICE_ROLES_LABEL = "Device roles"

internal fun spaceViewLabel(scope: String) = scope.spaceLabel()

internal fun captureDestinationLabel(role: String?, scope: String, workSafe: Boolean): String = when {
    workSafe -> "New clipboard clips are captured in Work while Work Safe is on."
    role == "work" || role == "personal" -> "New clipboard clips are captured in ${role.spaceLabel()} because of this device’s role."
    else -> "New clipboard clips that match no rule or automatic suggestion are captured in ${if (scope == "work") "Work" else "Personal"}."
}

internal fun deviceRoleLabel(role: String): String = when (role) {
    "personal" -> "Personal only"
    "work" -> "Work only"
    else -> "Both"
}

private fun String.spaceLabel() = replaceFirstChar { it.uppercase() }

private data class RoutingRule(
    val id: String? = null,
    val kind: MatchKind = MatchKind.DOMAIN,
    val pattern: String = "",
    val target: String = "work",
    val priority: Int,
    val enabled: Boolean = true
) {
    fun args() = JSONObject()
        .put("rule_id", id)
        .put("match_kind", kind.key)
        .put("pattern", pattern.trim())
        .put("target_space", target)
        .put("priority", priority)
        .put("enabled", enabled)
}

private data class SpaceDevice(
    val id: String,
    val name: String,
    val role: String,
    val platform: String,
    val local: Boolean,
    val allowed: Int
) {
    val description: String get() {
        if (local) return "This device · $platform"
        val mask = when (role) { "work" -> 2; "personal" -> 1; else -> 3 }
        val receives = when (allowed and mask) {
            1 -> "Personal only"
            2 -> "Work only"
            3 -> "Personal and Work"
            else -> "No matching space"
        }
        return "$platform · $receives"
    }
}

private data class SpacesState(
    val enabled: Boolean,
    val scope: String,
    val workSafe: Boolean,
    val autoDetect: Boolean,
    val devices: List<SpaceDevice>,
    val rules: List<RoutingRule>
) {
    val captureHint: String
        get() = captureDestinationLabel(devices.firstOrNull { it.local }?.role, scope, workSafe)
}

private fun JSONObject.spaceRows(key: String): List<JSONObject> =
    getJSONArray(key).let { rows -> List(rows.length()) { rows.getJSONObject(it) } }

private suspend fun requestSpaces(op: String, args: JSONObject): SpacesState = withContext(Dispatchers.IO) {
    val result = UniSyncBridge.workspace("spaces.$op", args)
    SpacesState(
        result.getBoolean("enabled"), result.getString("active_scope"), result.getBoolean("work_safe"),
        result.getBoolean("auto_detect_app_space"),
        result.spaceRows("devices").map {
            SpaceDevice(
                it.getString("id"), it.getString("name"), it.getString("role"),
                it.getString("platform"), it.getBoolean("is_self"), it.getInt("allowed_spaces")
            )
        },
        result.spaceRows("routing_rules").map { row ->
            RoutingRule(
                row.getString("rule_id"),
                MatchKind.entries.firstOrNull { it.key == row.optString("match_kind") } ?: MatchKind.UNKNOWN,
                row.getString("pattern"), row.getString("target_space"), row.getInt("priority"), row.getBoolean("enabled")
            )
        }
    )
}

@Composable
private fun SpaceNote(text: String, error: Boolean = false) {
    val c = UniSyncTheme.colors
    Text(
        text, style = MaterialTheme.typography.bodySmall,
        color = if (error) c.status.danger.fg else c.text.secondary,
        modifier = Modifier.padding(vertical = 6.dp)
    )
}

@Composable
private fun SpaceSwitch(title: String, hint: String, checked: Boolean, enabled: Boolean, onChange: (Boolean) -> Unit) {
    SettingRow(
        title, subtitle = hint,
        modifier = Modifier.toggleable(value = checked, enabled = enabled, role = Role.Switch, onValueChange = onChange)
    ) { UniSyncSwitch(checked, null, enabled = enabled) }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun SpacesScreen(actions: ClipActions, modifier: Modifier = Modifier) {
    val scope = rememberCoroutineScope()
    var snapshot by remember { mutableStateOf<SpacesState?>(null) }
    var loading by remember { mutableStateOf<String?>(null) }
    val busy = loading != null
    var refreshPending by remember { mutableStateOf(false) }
    val version by UniSyncBridge.stateVersion.collectAsStateWithLifecycle()
    val status by UniSyncBridge.status.collectAsStateWithLifecycle()
    var problem by remember { mutableStateOf<String?>(null) }
    var editor by remember { mutableStateOf<RoutingRule?>(null) }
    var deleting by remember { mutableStateOf<RoutingRule?>(null) }

    fun request(op: String, args: JSONObject = JSONObject()) {
        if (loading != null) {
            if (op == "state") refreshPending = true
            return
        }
        loading = op
        if (op != "state" || editor == null) problem = null
        scope.launch {
            try {
                val updated = requestSpaces(op, args)
                snapshot = updated
                if (op != "state") actions.confirmFeedback()
                if (op != "state" || updated.workSafe) {
                    editor = null
                    deleting = null
                }
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) {
                if (op == "state" || op == "work_safe") {
                    snapshot = null
                    editor = null
                    deleting = null
                }
                problem = e.message ?: "Could not update Spaces. Try again."
                actions.rejectFeedback()
                if (editor == null && snapshot != null) actions.message(problem.orEmpty())
            } finally {
                loading = null
                if (refreshPending) {
                    refreshPending = false
                    request("state")
                }
            }
        }
    }

    fun toggle(op: String, value: Boolean) = request(op, JSONObject().put("enabled", value))
    LaunchedEffect(version, status?.deviceId, status?.circleId, status?.circleEpoch) { request("state") }
    val state = snapshot
    PullToRefreshBox(
        isRefreshing = loading == "state" && state != null,
        onRefresh = { request("state") },
        modifier = modifier.fillMaxSize()
    ) {
        LazyColumn(
            modifier = Modifier.fillMaxSize().imePadding(),
            contentPadding = PaddingValues(horizontal = UniSyncSpacing.screen, vertical = 12.dp),
            verticalArrangement = Arrangement.spacedBy(UniSyncSpacing.sectionGap)
        ) {
            if (busy && state == null) item { LinearProgressIndicator(Modifier.fillMaxWidth()) }
            if (problem != null && editor == null) item {
                SpaceNote(problem.orEmpty(), error = true)
                TextButton(onClick = { request("state") }, enabled = !busy) { Text("Reload Spaces") }
            }
            if (state == null) return@LazyColumn
            item {
                SettingsGroup("Personal & Work", UniSyncIcons.ShieldIdle) {
                    SpaceSwitch(
                        "Use Spaces", "Separate your clipboard history into Personal and Work.",
                        state.enabled, !busy && !state.workSafe
                    ) { toggle("enabled", it) }
                    if (state.enabled) {
                        SettingsDivider()
                        SpaceSwitch(
                            WORK_SAFE_LABEL, "Hide Personal clips while sharing your screen and send new captures to Work.",
                            state.workSafe, !busy
                        ) { toggle("work_safe", it) }
                        SettingsDivider()
                        if (state.workSafe) {
                            SettingRow("History view: Work", subtitle = state.captureHint) {
                                UniSyncPill("Locked", style = PillStyle.INFO, icon = UniSyncIcons.LocalOnly)
                            }
                        } else {
                            SettingRow(SPACE_VIEW_LABEL, subtitle = state.captureHint)
                            SegmentedControl(
                                options = listOf("personal", "work", "both"), selected = state.scope,
                                label = ::spaceViewLabel, modifier = Modifier.fillMaxWidth().alpha(if (busy) 0.5f else 1f),
                                onSelect = { if (!busy && it != state.scope) request("scope", JSONObject().put("scope", it)) }
                            )
                            SpaceNote("Open a clip’s details to move it or share it once to the other space for up to 15 minutes.")
                        }
                    }
                }
            }
            if (state.workSafe || loading == "work_safe") return@LazyColumn
            item {
                SettingsGroup(DEVICE_ROLES_LABEL, UniSyncIcons.Circle) {
                    SpaceNote("A single space on this device takes priority over rules. Other devices can only receive spaces they also allow.")
                    state.devices.forEach { device ->
                        SettingsDivider()
                        SettingRow(device.name, subtitle = device.description)
                        SegmentedControl(
                            listOf("personal", "work", "dual"), device.role, ::deviceRoleLabel,
                            onSelect = { role ->
                                if (!busy && role != device.role) request("role", JSONObject().put("device_id", device.id).put("role", role))
                            },
                            modifier = Modifier.fillMaxWidth().padding(bottom = 8.dp).alpha(if (busy) 0.5f else 1f)
                        )
                    }
                    if (!state.enabled) SpaceNote("Device roles still apply when Spaces is off.")
                }
            }
            item {
                SettingsGroup("Automatic routing", UniSyncIcons.Rules) {
                    SpaceSwitch(
                        "Detect apps and domains", "Use available source names and domains for rules and built-in suggestions.",
                        state.autoDetect, !busy
                    ) { toggle("auto_detect", it) }
                    SettingsDivider()
                    SpaceNote(when {
                        !state.enabled -> "Enable Spaces to use your rules."
                        state.devices.any { it.local && it.role != "dual" } -> "Set this device’s role to Both to use your rules."
                        !state.autoDetect -> "App and domain matches are off. Schedules still run."
                        else -> "Lower priority numbers run first. A matching rule takes priority over automatic detection."
                    })
                    state.rules.forEach { rule ->
                        SettingsDivider()
                        SettingRow(
                            title = rule.pattern,
                            subtitle = buildString {
                                append("${rule.kind.title} → ${rule.target.spaceLabel()} · Priority ${rule.priority}")
                                if (!rule.kind.supportedOnAndroid) append("\nUnavailable on this phone")
                            },
                            onClick = if (busy || rule.kind == MatchKind.UNKNOWN) null else ({ problem = null; editor = rule })
                        ) {
                            UniSyncSwitch(
                                rule.enabled, { request("save_rule", rule.copy(enabled = it).args()) },
                                modifier = Modifier.semantics { contentDescription = "Enable rule for ${rule.pattern}" },
                                enabled = !busy && rule.kind != MatchKind.UNKNOWN
                            )
                        }
                    }
                    OutlinedButton(
                        enabled = !busy, modifier = Modifier.fillMaxWidth(),
                        onClick = {
                            problem = null
                            val highest = state.rules.maxOfOrNull { it.priority } ?: 0
                            editor = RoutingRule(priority = highest.coerceAtMost(Int.MAX_VALUE - 10) + 10)
                        }
                    ) {
                        Icon(UniSyncIcons.Add, contentDescription = null)
                        Text("Add routing rule")
                    }
                    if (state.rules.isNotEmpty()) SpaceNote("Tap a rule to edit its priority, destination or pattern.")
                }
            }
        }
    }

    if (state == null || state.workSafe || loading == "work_safe") return
    editor?.let { rule ->
        SpaceRuleEditor(
            rule, busy, problem,
            onDismiss = { editor = null; problem = null },
            onSave = { request("save_rule", it.args()) },
            onDelete = { deleting = rule }
        )
    }
    deleting?.let { rule ->
        ConfirmDialog(
            title = "Delete this rule?",
            text = "New captures will no longer use the rule for “${rule.pattern}”.",
            confirmLabel = "Delete rule",
            enabled = !busy,
            onDismiss = { deleting = null },
            onConfirm = { request("delete_rule", JSONObject().put("rule_id", rule.id)) }
        )
    }
}

@Composable
private fun SpaceRuleEditor(
    initial: RoutingRule,
    busy: Boolean,
    problem: String?,
    onDismiss: () -> Unit,
    onSave: (RoutingRule) -> Unit,
    onDelete: () -> Unit
) {
    var expanded by remember { mutableStateOf(false) }
    var kind by remember { mutableStateOf(initial.kind) }
    var pattern by remember { mutableStateOf(initial.pattern) }
    var target by remember { mutableStateOf(initial.target) }
    var priority by remember { mutableStateOf(initial.priority.toString()) }
    AlertDialog(
        onDismissRequest = { if (!busy) onDismiss() },
        title = { Text(if (initial.id == null) "New routing rule" else "Edit routing rule") },
        text = {
            Column(
                Modifier.verticalScroll(rememberScrollState()),
                verticalArrangement = Arrangement.spacedBy(10.dp)
            ) {
                Box {
                    OutlinedButton(onClick = { expanded = true }, enabled = !busy, modifier = Modifier.fillMaxWidth()) {
                        Text(kind.title)
                        Icon(UniSyncIcons.Expand, contentDescription = "Match type")
                    }
                    DropdownMenu(expanded = expanded, onDismissRequest = { expanded = false }) {
                        MatchKind.entries.filter { it.supportedOnAndroid }.forEach { choice ->
                            DropdownMenuItem(text = { Text(choice.title) }, onClick = { kind = choice; expanded = false })
                        }
                    }
                }
                OutlinedTextField(
                    pattern, { pattern = it }, label = { Text("Match pattern") },
                    singleLine = true, enabled = !busy, colors = uniSyncFieldColors(),
                    modifier = Modifier.fillMaxWidth(), supportingText = { Text(kind.hint) }
                )
                Text("Route to", color = UniSyncTheme.colors.text.secondary)
                SegmentedControl(
                    listOf("personal", "work"), target, { it.spaceLabel() },
                    onSelect = { if (!busy) target = it },
                    modifier = Modifier.fillMaxWidth().alpha(if (busy) 0.5f else 1f)
                )
                OutlinedTextField(
                    priority, { priority = it }, label = { Text("Priority") }, singleLine = true,
                    supportingText = {
                        Text(if (priority.toIntOrNull() == null) "Enter a whole number." else "Lower numbers run first.")
                    },
                    keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Ascii),
                    isError = priority.toIntOrNull() == null,
                    enabled = !busy, colors = uniSyncFieldColors(), modifier = Modifier.fillMaxWidth()
                )
                if (problem != null) SpaceNote(problem, error = true)
                if (initial.id != null) {
                    TextButton(onClick = onDelete, enabled = !busy) {
                        Text("Delete rule", color = UniSyncTheme.colors.status.danger.fg)
                    }
                }
            }
        },
        confirmButton = {
            TextButton(
                enabled = !busy && pattern.isNotBlank() && priority.toIntOrNull() != null,
                onClick = {
                    priority.toIntOrNull()?.let {
                        onSave(initial.copy(kind = kind, pattern = pattern, target = target, priority = it))
                    }
                }
            ) { Text(if (busy) "Saving…" else "Save") }
        },
        dismissButton = { TextButton(onClick = onDismiss, enabled = !busy) { Text("Cancel") } }
    )
}

/** Shown inside the existing detail sheet. The bridge rechecks visibility on every operation. */
@Composable
fun ClipSpaceControls(itemId: String, onDismiss: () -> Unit) {
    val scope = rememberCoroutineScope()
    val context = LocalContext.current
    val version by UniSyncBridge.stateVersion.collectAsStateWithLifecycle()
    var data by remember(itemId) { mutableStateOf<JSONObject?>(null) }
    var pending by remember(itemId) { mutableStateOf<String?>(null) }
    var busy by remember(itemId) { mutableStateOf(false) }
    var error by remember(itemId) { mutableStateOf<String?>(null) }

    fun submit(operation: String, target: String? = null) {
        if (busy) return
        busy = true
        error = null
        scope.launch {
            try {
                val updated = withContext(Dispatchers.IO) {
                    val args = JSONObject().put("item_id", itemId).put("target_space", target)
                    UniSyncBridge.workspace("spaces.$operation", args)
                }
                data = updated
                if (operation == "move") {
                    val destination = updated.getString("space_id").spaceLabel()
                    Toast.makeText(context, "Moved to $destination", Toast.LENGTH_SHORT).show()
                    onDismiss()
                }
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) {
                if (operation == "item") data = null
                error = e.message ?: "Could not update the clip's space."
            } finally {
                busy = false
            }
        }
    }

    LaunchedEffect(itemId, version) {
        pending = null
        submit("item")
    }
    if (error != null) {
        SpaceNote(error.orEmpty(), error = true)
        OutlinedButton(onClick = { submit("item") }, enabled = !busy) { Text("Reload clip space") }
    }
    val state = data ?: return
    if (!state.optBoolean("enabled")) return
    val source = state.getString("space_id")
    val target = if (source == "work") "personal" else "work"
    val until = state.optLong("bridged_expires_at_ms", 0L)
    val received = state.getBoolean("is_received_bridge")
    var live by remember(itemId, until) { mutableStateOf(until > System.currentTimeMillis()) }
    LaunchedEffect(itemId, until) {
        if (live) {
            delay((until - System.currentTimeMillis()).coerceAtLeast(0L))
            live = false
        }
    }
    val locked = state.optBoolean("work_safe")
    ClipActionGroup {
        SettingRow("Space", modifier = Modifier.padding(horizontal = 16.dp), trailing = {
            Text(source.spaceLabel(), color = UniSyncTheme.colors.text.secondary)
        }, subtitle = when {
            locked -> "Work Safe is on. You can’t move or share this clip between Spaces."
            received -> "Temporary copies can’t be forwarded."
            live -> "Shared once to " + target.spaceLabel() + " until " + absoluteTime(until)
            else -> null
        })
        if (!locked && !received && error == null) {
            SettingsDivider()
            ClipActionRow("Move to ${target.spaceLabel()}", UniSyncIcons.Transfers, enabled = !busy) {
                pending = "move"
            }
            if (!live) {
                SettingsDivider()
                ClipActionRow("Share once to ${target.spaceLabel()}", UniSyncIcons.Share,
                    subtitle = "15 minutes", enabled = !busy) {
                    pending = "bridge"
                }
            }
        }
    }
    if (locked || received || error != null) return
    pending?.let { op ->
        val bridge = op == "bridge"
        AlertDialog(
            onDismissRequest = { pending = null },
            title = { Text(if (bridge) "Share once to ${target.spaceLabel()}?" else "Move to ${target.spaceLabel()}?") },
            text = {
                Text(if (bridge) {
                    "Devices allowed in ${target.spaceLabel()} can receive this clip for up to 15 minutes. The original stays in ${source.spaceLabel()}."
                } else {
                    "This changes the clip’s space and lets devices allowed in ${target.spaceLabel()} receive it. Existing copies may remain on other devices."
                })
            },
            confirmButton = {
                TextButton(onClick = { pending = null; submit(op, target) }) {
                    Text(if (bridge) "Share once" else "Move")
                }
            },
            dismissButton = { TextButton(onClick = { pending = null }) { Text("Cancel") } }
        )
    }
}
