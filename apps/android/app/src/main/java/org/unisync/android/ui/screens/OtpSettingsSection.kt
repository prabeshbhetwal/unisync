package org.unisync.android.ui.screens

import android.Manifest
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LifecycleEventEffect
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.unisync.android.nativebridge.CustomOtpRule
import org.unisync.android.nativebridge.OtpConfig
import org.unisync.android.nativebridge.UniSyncBridge
import org.unisync.android.otp.OtpCaptureCoordinator
import org.unisync.android.otp.OtpHealthChecker
import org.unisync.android.service.BatteryOptimizationHelper
import org.unisync.android.otp.OtpHealthOverallStatus
import org.unisync.android.service.UniSyncForegroundService
import org.unisync.android.ui.components.ConfirmDialog
import org.unisync.android.ui.components.PillStyle
import org.unisync.android.ui.components.SettingRow
import org.unisync.android.ui.components.SettingsDivider
import org.unisync.android.ui.components.SettingsGroup
import org.unisync.android.ui.components.UniSyncIconButton
import org.unisync.android.ui.components.UniSyncIcons
import org.unisync.android.ui.components.UniSyncPill
import org.unisync.android.ui.components.UniSyncSwitch
import org.unisync.android.ui.components.uniSyncFieldColors
import org.unisync.android.ui.state.ClipActions
import org.unisync.android.ui.state.formatOtpCode
import org.unisync.android.ui.theme.UniSyncCaption
import org.unisync.android.ui.theme.UniSyncCode
import org.unisync.android.ui.theme.UniSyncPrefsState
import org.unisync.android.ui.theme.UniSyncTheme
import java.util.UUID

/**
 * Settings section for UniSync Cross-Device OTP Bridge, Samsung One UI & Android 15 Health Check,
 * optional opt-in SMS fallback, custom OTP rules, and live diagnostic Test OTP Capture.
 */
@OptIn(ExperimentalLayoutApi::class)
@Composable
fun OtpSettingsSection(
    prefs: UniSyncPrefsState,
    otpConfig: OtpConfig,
    onOtpConfigUpdated: (OtpConfig) -> Unit,
    actions: ClipActions,
    onOpenCodes: () -> Unit = {}
) {
    val c = UniSyncTheme.colors
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    val engineState by UniSyncForegroundService.engineState.collectAsStateWithLifecycle()
    val redactionFlag by OtpCaptureCoordinator.redactionDetected.collectAsStateWithLifecycle()

    var healthTick by remember { mutableIntStateOf(0) }
    var runningTest by remember { mutableStateOf(false) }
    var lastTestSummary by remember { mutableStateOf<String?>(null) }
    var editingRule by remember { mutableStateOf<CustomOtpRule?>(null) }
    var deletingRule by remember(otpConfig.customRules) { mutableStateOf<CustomOtpRule?>(null) }
    var showExpiration by remember { mutableStateOf(false) }

    LifecycleEventEffect(Lifecycle.Event.ON_RESUME) {
        healthTick++
    }

    LaunchedEffect(otpConfig) {
        OtpCaptureCoordinator.syncConfigPrefs(context, otpConfig)
        healthTick++
    }

    val health = remember(healthTick, engineState, prefs.otpSmsFallbackEnabled, otpConfig.enabled, redactionFlag) {
        OtpHealthChecker.inspect(context)
    }

    fun persistConfig(next: OtpConfig, successToast: String? = null) {
        OtpCaptureCoordinator.syncConfigPrefs(context, next)
        onOtpConfigUpdated(next)
        scope.launch {
            val result = withContext(Dispatchers.IO) { UniSyncBridge.setOtpConfig(next) }
            result.onSuccess { saved ->
                OtpCaptureCoordinator.syncConfigPrefs(context, saved)
                onOtpConfigUpdated(saved)
                MailCodes.resume(context.applicationContext)
                if (successToast != null) {
                    actions.confirmFeedback()
                    actions.message(successToast)
                }
            }.onFailure { err ->
                OtpCaptureCoordinator.syncConfigPrefs(context, otpConfig)
                onOtpConfigUpdated(otpConfig)
                actions.rejectFeedback()
                actions.message(err.message ?: "Couldn't save this setting")
            }
        }
    }

    val smsPermissionLauncher = rememberLauncherForActivityResult(
        contract = ActivityResultContracts.RequestPermission()
    ) { granted ->
        if (granted) {
            prefs.updateOtpSmsFallbackEnabled(true)
            OtpCaptureCoordinator.clearRedactionDetected(context)
            actions.confirmFeedback()
            actions.message("UniSync can now read codes from SMS")
        } else {
            prefs.updateOtpSmsFallbackEnabled(false)
            actions.rejectFeedback()
            actions.message("SMS stays off. Codes still come from notifications.")
        }
        healthTick++
    }

    deletingRule?.let { rule ->
        ConfirmDialog(
            title = "Delete rule?",
            text = "“${rule.name}” will stop finding new codes. Existing clips will stay in your history.",
            confirmLabel = "Delete rule",
            onDismiss = { deletingRule = null },
            onConfirm = {
                val rules = otpConfig.customRules.filterNot { it.id == rule.id }
                persistConfig(otpConfig.copy(customRules = rules), "Rule deleted")
            }
        )
    }

    editingRule?.let { rule ->
        val existing = otpConfig.customRules.any { it.id == rule.id }
        var ruleNameDraft by remember(rule.id) { mutableStateOf(rule.name) }
        var rulePatternDraft by remember(rule.id) { mutableStateOf(rule.pattern) }
        var ruleServiceDraft by remember(rule.id) { mutableStateOf(rule.serviceHint.orEmpty()) }
        val pattern = rulePatternDraft.trim()
        val patternError = remember(pattern) {
            when {
                pattern.encodeToByteArray().size > 512 -> "Use at most 512 bytes."
                runCatching { Regex(pattern) }.isFailure -> "Check the regular expression."
                else -> null
            }
        }
        AlertDialog(
            onDismissRequest = { editingRule = null },
            containerColor = c.surface.floating,
            titleContentColor = c.text.primary,
            textContentColor = c.text.secondary,
            shape = RoundedCornerShape(16.dp),
            title = { Text(if (existing) "Edit rule" else "Add rule") },
            text = {
                Column(Modifier.verticalScroll(rememberScrollState()), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    Text(
                        "Match regional or enterprise verification formats with a regular expression. Capture group 1 extracts the code.",
                        style = MaterialTheme.typography.bodySmall
                    )
                    OutlinedTextField(
                        value = ruleNameDraft,
                        onValueChange = { ruleNameDraft = it },
                        label = { Text("Rule name") },
                        placeholder = { Text("e.g. Acme SSO") },
                        singleLine = true,
                        shape = RoundedCornerShape(8.dp),
                        colors = uniSyncFieldColors(),
                        modifier = Modifier.fillMaxWidth()
                    )
                    OutlinedTextField(
                        value = rulePatternDraft,
                        onValueChange = { rulePatternDraft = it },
                        label = { Text("Regex pattern") },
                        placeholder = { Text("ACME-(\\d{6})") },
                        isError = patternError != null,
                        supportingText = patternError?.let { { Text(it) } },
                        singleLine = true,
                        textStyle = UniSyncCode.copy(color = c.text.primary),
                        shape = RoundedCornerShape(8.dp),
                        colors = uniSyncFieldColors(),
                        modifier = Modifier.fillMaxWidth()
                    )
                    OutlinedTextField(
                        value = ruleServiceDraft,
                        onValueChange = { ruleServiceDraft = it },
                        label = { Text("Service label (optional)") },
                        placeholder = { Text("Acme Corp") },
                        singleLine = true,
                        shape = RoundedCornerShape(8.dp),
                        colors = uniSyncFieldColors(),
                        modifier = Modifier.fillMaxWidth()
                    )
                }
            },
            confirmButton = {
                val valid = ruleNameDraft.isNotBlank() && pattern.isNotEmpty() && patternError == null
                TextButton(
                    enabled = valid,
                    onClick = {
                        val saved = rule.copy(
                            name = ruleNameDraft.trim(),
                            pattern = pattern,
                            serviceHint = ruleServiceDraft.trim().ifEmpty { null }
                        )
                        val rules = if (existing) {
                            otpConfig.customRules.map { if (it.id == saved.id) saved else it }
                        } else otpConfig.customRules + saved
                        editingRule = null
                        persistConfig(otpConfig.copy(customRules = rules), "Rule saved")
                    }
                ) { Text("Save", color = c.accent.fg) }
            },
            dismissButton = {
                TextButton(onClick = { editingRule = null }) { Text("Cancel") }
            }
        )
    }

    SettingsGroup("Verification codes", UniSyncIcons.OtpKey) {
        SettingRow(
            title = "Find verification codes",
            subtitle = "Finds sign-in codes on this phone and sends only the code to your other devices.",
            modifier = Modifier
                .fillMaxWidth()
                .toggleable(
                    value = otpConfig.enabled,
                    role = Role.Switch,
                    onValueChange = { enabled -> persistConfig(otpConfig.copy(enabled = enabled)) }
                ),
            trailing = {
                UniSyncSwitch(
                    checked = otpConfig.enabled,
                    onCheckedChange = null
                )
            }
        )
        SettingsDivider()
        SettingRow(
            title = "Auto-copy incoming codes",
            subtitle = "Puts a new code on this phone’s clipboard when Android allows it.",
            modifier = Modifier
                .fillMaxWidth()
                .toggleable(
                    value = otpConfig.autoCopyIncoming,
                    enabled = otpConfig.enabled,
                    role = Role.Switch,
                    onValueChange = { v -> persistConfig(otpConfig.copy(autoCopyIncoming = v)) }
                ),
            trailing = {
                UniSyncSwitch(
                    checked = otpConfig.autoCopyIncoming,
                    enabled = otpConfig.enabled,
                    onCheckedChange = null
                )
            }
        )
        SettingsDivider()
        SettingRow(
            title = "Delete codes after pasting",
            subtitle = "Deletes received codes after pasting or copying from details or notifications. The Copy code button on a card keeps the code.",
            modifier = Modifier
                .fillMaxWidth()
                .toggleable(
                    value = otpConfig.burnAfterPaste,
                    enabled = otpConfig.enabled,
                    role = Role.Switch,
                    onValueChange = { v -> persistConfig(otpConfig.copy(burnAfterPaste = v)) }
                ),
            trailing = {
                UniSyncSwitch(
                    checked = otpConfig.burnAfterPaste,
                    enabled = otpConfig.enabled,
                    onCheckedChange = null
                )
            }
        )
        SettingsDivider()
        SettingRow(
            title = "Hide codes until you show them",
            subtitle = "Shows ••• ••• until you choose to show the code.",
            modifier = Modifier
                .fillMaxWidth()
                .toggleable(
                    value = otpConfig.maskByDefault,
                    enabled = otpConfig.enabled,
                    role = Role.Switch,
                    onValueChange = { v -> persistConfig(otpConfig.copy(maskByDefault = v)) }
                ),
            trailing = {
                UniSyncSwitch(
                    checked = otpConfig.maskByDefault,
                    enabled = otpConfig.enabled,
                    onCheckedChange = null
                )
            }
        )
        SettingsDivider()
        SettingRow(
            title = "Keep codes for",
            subtitle = "Used when a message doesn’t say when its code expires.",
            onClick = { showExpiration = true },
            trailing = {
                Box {
                    UniSyncPill("${otpConfig.defaultTtlSecs / 60} min", style = PillStyle.ACCENT, uppercase = false)
                    DropdownMenu(expanded = showExpiration, onDismissRequest = { showExpiration = false }) {
                        listOf(120L, 300L, 600L).forEach { seconds ->
                            DropdownMenuItem(
                                text = { Text("${seconds / 60} min") },
                                onClick = {
                                    showExpiration = false
                                    persistConfig(otpConfig.copy(defaultTtlSecs = seconds))
                                }
                            )
                        }
                    }
                }
            }
        )
        SettingsDivider()
        SettingRow(
            title = "Clear the clipboard when a code expires",
            subtitle = "Clears a copied code when it expires.",
            modifier = Modifier
                .fillMaxWidth()
                .toggleable(
                    value = otpConfig.autoClearClipboardOnExpiry,
                    enabled = otpConfig.enabled,
                    role = Role.Switch,
                    onValueChange = { v -> persistConfig(otpConfig.copy(autoClearClipboardOnExpiry = v)) }
                ),
            trailing = {
                UniSyncSwitch(
                    checked = otpConfig.autoClearClipboardOnExpiry,
                    enabled = otpConfig.enabled,
                    onCheckedChange = null
                )
            }
        )

        SettingsDivider()

        // Layer 3: Health Check summary
        SettingRow(
            title = "Capture reliability",
            subtitle = when (health.overallStatus) {
                OtpHealthOverallStatus.READY -> "UniSync is ready to read codes."
                OtpHealthOverallStatus.ATTENTION -> "Check the battery and SMS options below."
                OtpHealthOverallStatus.SETUP_REQUIRED -> "Let UniSync read notifications or SMS to find codes."
            },
            trailing = {
                val style = when (health.overallStatus) {
                    OtpHealthOverallStatus.READY -> PillStyle.SUCCESS
                    OtpHealthOverallStatus.ATTENTION -> PillStyle.WARNING
                    OtpHealthOverallStatus.SETUP_REQUIRED -> PillStyle.DANGER
                }
                UniSyncPill(health.overallStatus.label, style = style, icon = UniSyncIcons.Health, uppercase = false)
            }
        )

        SettingRow(
            title = "Read codes from notifications",
            subtitle = "Looks for codes in notifications on this phone. Message text isn’t logged.",
            onClick = { runCatching { context.startActivity(OtpHealthChecker.notificationAccessIntent()) } },
            trailing = {
                UniSyncPill(
                    text = if (health.notificationAccessGranted) "Granted" else "Enable",
                    style = if (health.notificationAccessGranted) PillStyle.SUCCESS else PillStyle.ACCENT,
                    uppercase = false
                )
            }
        )

        SettingRow(
            title = "Read codes from SMS",
            subtitle = if (health.smsFallbackActive) {
                "On. Codes are read from SMS when Android hides them in notifications."
            } else {
                "Use this if Android 15 or later hides codes in notifications."
            },
            modifier = Modifier
                .fillMaxWidth()
                .toggleable(
                    value = health.smsFallbackActive,
                    enabled = otpConfig.enabled,
                    role = Role.Switch,
                    onValueChange = { wantEnable ->
                        if (wantEnable) {
                            if (health.smsPermissionGranted) {
                                prefs.updateOtpSmsFallbackEnabled(true)
                                OtpCaptureCoordinator.clearRedactionDetected(context)
                                actions.confirmFeedback()
                                actions.message("Reading codes from SMS is on")
                            } else {
                                smsPermissionLauncher.launch(Manifest.permission.RECEIVE_SMS)
                            }
                        } else {
                            prefs.updateOtpSmsFallbackEnabled(false)
                            actions.message("Reading codes from SMS is off")
                        }
                        healthTick++
                    }
                ),
            trailing = {
                UniSyncSwitch(
                    checked = health.smsFallbackActive,
                    enabled = otpConfig.enabled,
                    onCheckedChange = null
                )
            }
        )

        if (health.needsAndroid15SmsHint) {
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(vertical = 4.dp)
                    .clip(RoundedCornerShape(10.dp))
                    .background(c.e2ee.attention.bg)
                    .border(1.dp, c.e2ee.attention.border, RoundedCornerShape(10.dp))
                    .padding(10.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp)
            ) {
                Icon(UniSyncIcons.Warning, contentDescription = null, tint = c.e2ee.attention.fg, modifier = Modifier.size(18.dp))
                Text(
                    text = health.android15Guidance,
                    style = MaterialTheme.typography.bodySmall,
                    color = c.e2ee.attention.fg
                )
            }
        }

        SettingRow(
            title = if (health.isSamsungDevice) "Samsung Battery Unrestricted" else "Battery optimization",
            subtitle = if (health.batteryUnrestricted) {
                "Unrestricted. Android won’t delay codes to save battery."
            } else if (health.isSamsungDevice) {
                health.samsungBatteryGuidance
            } else {
                "Open App battery usage and choose Unrestricted so codes arrive sooner."
            },
            onClick = {
                if (!BatteryOptimizationHelper.launchExemptionFlow(context)) {
                    actions.message("Open Android Settings → Apps → UniSync → App battery usage.")
                }
            },
            trailing = {
                UniSyncPill(
                    text = if (health.batteryUnrestricted) "Unrestricted" else "Configure",
                    style = if (health.batteryUnrestricted) PillStyle.SUCCESS else PillStyle.WARNING,
                    icon = UniSyncIcons.Battery,
                    uppercase = false
                )
            }
        )

        SettingRow(
            title = "Background sync",
            subtitle = if (health.foregroundServiceActive) {
                "On. Codes sync with your paired devices."
            } else {
                "Off. Tap to start."
            },
            onClick = {
                if (!health.foregroundServiceActive) {
                    UniSyncForegroundService.start(context)
                    healthTick++
                }
            },
            trailing = {
                UniSyncPill(
                    text = if (health.foregroundServiceActive) "Active" else "Stopped",
                    style = if (health.foregroundServiceActive) PillStyle.SUCCESS else PillStyle.NEUTRAL,
                    uppercase = false
                )
            }
        )

        SettingsDivider()

        // Custom OTP Rules
        SettingRow(
            title = "Your own rules",
            subtitle = if (otpConfig.customRules.isEmpty()) {
                "Add a rule when UniSync misses a code from your bank or work."
            } else {
                "${otpConfig.customRules.count { it.enabled }} of ${otpConfig.customRules.size} enabled"
            },
            onClick = {
                if (otpConfig.customRules.size >= 64) actions.message("You can save up to 64 rules")
                else editingRule = CustomOtpRule(UUID.randomUUID().toString(), "", "")
            },
            trailing = {
                UniSyncPill("Add rule", style = PillStyle.ACCENT, icon = UniSyncIcons.Rules, uppercase = false)
            }
        )

        otpConfig.customRules.forEach { rule ->
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(vertical = 4.dp)
                    .clip(RoundedCornerShape(8.dp))
                    .background(c.surface.overlay)
                    .padding(horizontal = 10.dp, vertical = 6.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp)
            ) {
                Column(Modifier.weight(1f)) {
                    Text(rule.name, style = MaterialTheme.typography.labelLarge, color = c.text.primary)
                    rule.serviceHint?.let { Text(it, style = UniSyncCaption, color = c.text.secondary) }
                    Text(rule.pattern, style = UniSyncCode, color = c.text.secondary)
                }
                UniSyncSwitch(
                    checked = rule.enabled,
                    modifier = Modifier.semantics { contentDescription = "Enable rule ${rule.name}" },
                    onCheckedChange = { enabled ->
                        val rules = otpConfig.customRules.map { if (it.id == rule.id) it.copy(enabled = enabled) else it }
                        persistConfig(otpConfig.copy(customRules = rules))
                    }
                )
                UniSyncIconButton(
                    icon = UniSyncIcons.Edit,
                    contentDescription = "Edit rule ${rule.name}",
                    onClick = { editingRule = rule }
                )
                UniSyncIconButton(
                    icon = UniSyncIcons.Delete,
                    contentDescription = "Delete rule ${rule.name}",
                    onClick = { deletingRule = rule },
                    tint = c.status.danger.fg
                )
            }
        }

        SuppressedOtpSources("Muted senders", otpConfig.suppressedSenders) { sender ->
            persistConfig(otpConfig.copy(suppressedSenders = otpConfig.suppressedSenders - sender), "Sender allowed")
        }
        SuppressedOtpSources("Muted apps", otpConfig.suppressedApps) { app ->
            persistConfig(otpConfig.copy(suppressedApps = otpConfig.suppressedApps - app), "App allowed")
        }

        SettingsDivider()

        // Diagnostic Test OTP Capture
        Column(
            modifier = Modifier.padding(vertical = 10.dp),
            verticalArrangement = Arrangement.spacedBy(8.dp)
        ) {
            Text(
                "Send a test code to check that your paired devices can receive it.",
                style = MaterialTheme.typography.bodySmall,
                color = c.text.secondary
            )
            FlowRow(
                horizontalArrangement = Arrangement.spacedBy(8.dp),
                verticalArrangement = Arrangement.spacedBy(8.dp)
            ) {
                Button(
                    enabled = !runningTest && otpConfig.enabled,
                    onClick = {
                        runningTest = true
                        scope.launch {
                            val result = OtpCaptureCoordinator.runDiagnosticTestCapture(context)
                            runningTest = false
                            result.onSuccess { item ->
                                val otp = item?.otpInfo
                                if (otp != null) {
                                    val summary = "Captured ${formatOtpCode(otp.code)} (${otp.serviceName ?: "UniSync Test"})"
                                    lastTestSummary = summary
                                    actions.confirmFeedback()
                                    actions.message(summary)
                                } else {
                                    lastTestSummary = "No code found. Check that Find verification codes is on."
                                    actions.rejectFeedback()
                                    actions.message(lastTestSummary ?: "No code found")
                                }
                            }.onFailure { err ->
                                lastTestSummary = err.message ?: "The test didn’t work"
                                actions.rejectFeedback()
                                actions.message(lastTestSummary ?: "The test didn’t work")
                            }
                        }
                    },
                    colors = ButtonDefaults.buttonColors(
                        containerColor = c.accent.solid,
                        contentColor = c.accent.onSolid
                    ),
                    modifier = Modifier.heightIn(min = 48.dp)
                ) {
                    Icon(UniSyncIcons.OtpKey, contentDescription = null, modifier = Modifier.size(18.dp))
                    Spacer(Modifier.size(8.dp))
                    Text(if (runningTest) "Testing…" else "Send a test code")
                }

                if (lastTestSummary != null) {
                    OutlinedButton(
                        onClick = onOpenCodes,
                        modifier = Modifier.heightIn(min = 48.dp)
                    ) {
                        Text("View in Codes")
                    }
                }
            }
            lastTestSummary?.let { summary ->
                Text(
                    text = summary,
                    style = UniSyncCaption,
                    color = c.accent.fg
                )
            }
        }
    }
}

@Composable
private fun SuppressedOtpSources(title: String, sources: List<String>, onAllow: (String) -> Unit) {
    if (sources.isEmpty()) return
    SettingsDivider()
    Text(title, style = MaterialTheme.typography.titleSmall, color = UniSyncTheme.colors.text.primary)
    sources.forEach { source ->
        SettingRow(title = source, onClick = { onAllow(source) }) {
            UniSyncPill("Allow", style = PillStyle.ACCENT, uppercase = false)
        }
    }
}
