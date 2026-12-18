package org.unisync.android.ui.screens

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
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.Icon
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
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.json.JSONObject
import org.unisync.android.nativebridge.UniSyncBridge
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

private enum class MatchKind(val key: String, val title: String, val hint: String) {
    APP("app_id", "App or capture source", "Try Android Share, Quick Tile or UniSync keyboard. Android* matches any source starting with Android."),
    DOMAIN("domain", "Domain", "example.org also matches its subdomains. Applies to copied links and code domain hints."),
    SCHEDULE("schedule", "Schedule (UTC)", "Use mon-fri 09:00-17:30 or 22:00-06:00. Times are UTC."),
    PROFILE("browser_profile", "Browser profile", "Android captures don’t include a browser profile. This rule will stay inactive here."),
    WIFI("wifi_ssid", "Wi-Fi name", "Android captures don’t include the network name. This rule will stay inactive here."),
    FOCUS("os_focus", "Focus mode", "Android captures don’t include a focus mode. This rule will stay inactive here.")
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
            3 -> "Both spaces"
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
)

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
                row.getString("rule_id"), MatchKind.entries.first { it.key == row.getString("match_kind") },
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

@Composable
fun SpacesScreen(actions: ClipActions, modifier: Modifier = Modifier) {
    val scope = rememberCoroutineScope()
    var snapshot by remember { mutableStateOf<SpacesState?>(null) }
    var busy by remember { mutableStateOf(false) }
    var problem by remember { mutableStateOf<String?>(null) }
    var editor by remember { mutableStateOf<RoutingRule?>(null) }
    var deleting by remember { mutableStateOf<RoutingRule?>(null) }

    fun request(op: String, args: JSONObject = JSONObject()) {
        if (busy) return
        busy = true
        problem = null
        scope.launch {
            try {
                snapshot = requestSpaces(op, args)
                if (op != "state") actions.confirmFeedback()
                editor = null
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) {
                problem = e.message ?: "Couldn’t update Spaces. Try again."
                actions.rejectFeedback()
                if (editor == null && snapshot != null) actions.message(problem.orEmpty())
            } finally {
                busy = false
            }
        }
    }

    fun toggle(op: String, value: Boolean) = request(op, JSONObject().put("enabled", value))
    LaunchedEffect(Unit) { request("state") }
    val state = snapshot
    LazyColumn(
        modifier = modifier.fillMaxSize().imePadding(),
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
                        "Work Safe", "Hide Personal clips while sharing your screen and send new captures to Work.",
                        state.workSafe, !busy
                    ) { toggle("work_safe", it) }
                    SettingsDivider()
                    if (state.workSafe) {
                        SettingRow("Work only", subtitle = "Turn off Work Safe to switch spaces.") {
                            UniSyncPill("Locked", style = PillStyle.INFO, icon = UniSyncIcons.LocalOnly)
                        }
                    } else {
                        SettingRow("Show in history", subtitle = "Unmatched captures go to " +
                            (if (state.scope == "work") "Work." else "Personal."))
                        SegmentedControl(
                            options = listOf("personal", "work", "both"), selected = state.scope,
                            label = { it.spaceLabel() }, modifier = Modifier.fillMaxWidth(),
                            onSelect = { if (it != state.scope) request("scope", JSONObject().put("scope", it)) }
                        )
                        SpaceNote("Open a clip’s details to move it or bridge it to the other space for up to 15 minutes.")
                    }
                }
            }
        }
        item {
            SettingsGroup("Device roles", UniSyncIcons.Circle) {
                SpaceNote("A single space on this device takes priority over rules. Other devices can only receive spaces they also allow.")
                state.devices.forEach { device ->
                    SettingsDivider()
                    SettingRow(device.name, subtitle = device.description)
                    SegmentedControl(
                        listOf("personal", "work", "dual"), device.role, { it.spaceLabel() },
                        onSelect = { role ->
                            if (role != device.role) request("role", JSONObject().put("device_id", device.id).put("role", role))
                        },
                        modifier = Modifier.fillMaxWidth().padding(bottom = 8.dp)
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
                    state.workSafe -> "Work Safe overrides all rules."
                    state.devices.any { it.local && it.role != "dual" } -> "Set this device to Dual to use your rules."
                    !state.autoDetect -> "App and domain matches are off. Schedules still run."
                    else -> "Lower priority numbers run first. A matching rule takes priority over automatic detection."
                })
                state.rules.forEach { rule ->
                    SettingsDivider()
                    SettingRow(
                        title = rule.pattern,
                        subtitle = "${rule.kind.title} → ${rule.target.spaceLabel()} · Priority ${rule.priority}",
                        onClick = if (busy) null else ({ problem = null; editor = rule })
                    ) {
                        UniSyncSwitch(
                            rule.enabled, { request("save_rule", rule.copy(enabled = it).args()) },
                            modifier = Modifier.semantics { contentDescription = "Enable rule for ${rule.pattern}" },
                            enabled = !busy
                        )
                    }
                }
                OutlinedButton(
                    enabled = !busy, modifier = Modifier.fillMaxWidth(),
                    onClick = {
                        problem = null
                        editor = RoutingRule(priority = (state.rules.size + 1) * 10)
                    }
                ) {
                    Icon(UniSyncIcons.Add, contentDescription = null)
                    Text("Add routing rule")
                }
                if (state.rules.isNotEmpty()) SpaceNote("Tap a rule to edit its priority, destination or pattern.")
            }
        }
    }

    editor?.let { rule ->
        SpaceRuleEditor(
            rule, busy, problem,
            onDismiss = { editor = null; problem = null },
            onSave = { request("save_rule", it.args()) },
            onDelete = { deleting = rule }
        )
    }
    deleting?.let { rule ->
        AlertDialog(
            onDismissRequest = { deleting = null },
            title = { Text("Delete this rule?") },
            text = { Text("New captures will no longer use the rule for “${rule.pattern}”.") },
            confirmButton = {
                TextButton(onClick = {
                    deleting = null
                    request("delete_rule", JSONObject().put("rule_id", rule.id))
                }) { Text("Delete", color = UniSyncTheme.colors.status.danger.fg) }
            },
            dismissButton = { TextButton(onClick = { deleting = null }) { Text("Cancel") } }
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
                        MatchKind.entries.forEach { choice ->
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
                    onSelect = { if (!busy) target = it }, modifier = Modifier.fillMaxWidth()
                )
                OutlinedTextField(
                    priority, { priority = it }, label = { Text("Priority") }, singleLine = true,
                    supportingText = { Text("Lower numbers run first.") },
                    keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Number),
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
                data = withContext(Dispatchers.IO) {
                    val args = JSONObject().put("item_id", itemId).put("target_space", target)
                    UniSyncBridge.workspace("spaces.$operation", args)
                }
                if (operation == "move") onDismiss()
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) {
                error = e.message ?: "Couldn’t update the clip’s space."
            } finally {
                busy = false
            }
        }
    }

    LaunchedEffect(itemId) { submit("item") }
    if (error != null) {
        SpaceNote(error.orEmpty(), error = true)
        TextButton(onClick = { submit("item") }, enabled = !busy) { Text("Reload clip space") }
        return
    }
    val state = data ?: return
    if (!state.optBoolean("enabled")) return
    val source = state.getString("space_id")
    val target = if (source == "work") "personal" else "work"
    val until = state.optLong("bridged_expires_at_ms", 0L)
    val received = state.optBoolean("is_bridged") && until == 0L
    val locked = state.optBoolean("work_safe")
    SettingsGroup("Space", UniSyncIcons.Transfers) {
        SettingRow(source.spaceLabel(), subtitle = when {
            locked -> "Work Safe is on. You can’t move or bridge this clip."
            received -> "Temporary copies can’t be forwarded."
            until > 0 -> "Bridged to ${target.spaceLabel()} until ${absoluteTime(until)}"
            else -> null
        })
        if (!locked && !received) {
            SettingsDivider()
            TextButton(onClick = { pending = "move" }, enabled = !busy) { Text("Move to ${target.spaceLabel()}") }
            if (until <= System.currentTimeMillis()) {
                TextButton(onClick = { pending = "bridge" }, enabled = !busy) {
                    Text("Bridge once to ${target.spaceLabel()}")
                }
            }
        }
    }
    pending?.let { op ->
        val bridge = op == "bridge"
        AlertDialog(
            onDismissRequest = { pending = null },
            title = { Text(if (bridge) "Bridge once to ${target.spaceLabel()}?" else "Move to ${target.spaceLabel()}?") },
            text = {
                Text(if (bridge) {
                    "Devices allowed in ${target.spaceLabel()} can receive this clip for up to 15 minutes. The original stays in ${source.spaceLabel()}."
                } else {
                    "This changes the clip’s space and lets devices allowed in ${target.spaceLabel()} receive it. Existing copies may remain on other devices."
                })
            },
            confirmButton = {
                TextButton(onClick = { pending = null; submit(op, target) }) {
                    Text(if (bridge) "Bridge once" else "Move")
                }
            },
            dismissButton = { TextButton(onClick = { pending = null }) { Text("Cancel") } }
        )
    }
}
