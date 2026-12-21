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
                actions.message(err.message ?: "Couldn't save OTP setting")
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
            actions.message("SMS fallback enabled for OTP capture")
        } else {
            prefs.updateOtpSmsFallbackEnabled(false)
            actions.rejectFeedback()
            actions.message("SMS permission denied · Notification Access stays active")
        }
        healthTick++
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
            title = { Text(if (existing) "Edit custom OTP rule" else "Add custom OTP rule") },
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
                        persistConfig(otpConfig.copy(customRules = rules), "Custom OTP rule saved")
                    }
                ) { Text("Save", color = c.accent.fg) }
            },
            dismissButton = {
                TextButton(onClick = { editingRule = null }) { Text("Cancel") }
            }
        )
    }

    SettingsGroup("OTP Sync & Health Check", UniSyncIcons.OtpKey) {
        SettingRow(
            title = "Cross-device OTP Sync",
            subtitle = "Extracts verification codes locally in memory and syncs only the code, service label, and expiry over E2EE.",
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
            subtitle = "Copies remote OTPs to this device's clipboard when allowed by Android.",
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
            title = "Burn after paste",
            subtitle = "Deletes the OTP across your Circle right after you copy or insert it.",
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
            title = "Mask codes by default",
            subtitle = "Shows ••• ••• on OTP cards and notifications until you tap Reveal.",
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
            title = "Code expiration",
            subtitle = "Default lifetime when a message gives no expiration time.",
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
            title = "Auto-clear clipboard on expiry",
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
                OtpHealthOverallStatus.READY -> "Notification bridge and background sync are ready."
                OtpHealthOverallStatus.ATTENTION -> "Review battery or Android 15 SMS fallback below for best reliability."
                OtpHealthOverallStatus.SETUP_REQUIRED -> "Enable Notification Access or optional SMS fallback to capture codes."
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
            title = "Notification Access (Layer 1)",
            subtitle = "Reads SMS, Gmail, Outlook, and authenticator alerts locally without logging message bodies.",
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
            title = "Optional SMS Fallback (Layer 2)",
            subtitle = if (health.smsFallbackActive) {
                "Active · direct RECEIVE_SMS fallback handles Android 15+ notification redaction."
            } else {
                "Opt-in direct APK fallback for SMS verification codes when Android 15+ hides sensitive notifications."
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
                                actions.message("SMS fallback enabled")
                            } else {
                                smsPermissionLauncher.launch(Manifest.permission.RECEIVE_SMS)
                            }
                        } else {
                            prefs.updateOtpSmsFallbackEnabled(false)
                            actions.message("SMS fallback disabled")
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
                "Unrestricted · Android allows background network access during Doze."
            } else if (health.isSamsungDevice) {
                health.samsungBatteryGuidance
            } else {
                "Open App battery usage and choose Unrestricted to reduce delays during Doze."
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
            title = "Foreground sync service",
            subtitle = if (health.foregroundServiceActive) {
                "Active · ready to relay OTPs across your Circle."
            } else {
                "Not running · tap to start encrypted background sync."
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
            title = "Custom OTP rules",
            subtitle = if (otpConfig.customRules.isEmpty()) {
                "Add optional regex rules for regional banks or enterprise SSO."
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
                    contentDescription = "Remove rule ${rule.name}",
                    onClick = {
                        val next = otpConfig.copy(customRules = otpConfig.customRules.filterNot { it.id == rule.id })
                        persistConfig(next, "Rule removed")
                    },
                    tint = c.status.danger.fg
                )
            }
        }

        SuppressedOtpSources("Suppressed senders", otpConfig.suppressedSenders) { sender ->
            persistConfig(otpConfig.copy(suppressedSenders = otpConfig.suppressedSenders - sender), "Sender allowed")
        }
        SuppressedOtpSources("Suppressed apps", otpConfig.suppressedApps) { app ->
            persistConfig(otpConfig.copy(suppressedApps = otpConfig.suppressedApps - app), "App allowed")
        }

        SettingsDivider()

        // Diagnostic Test OTP Capture
        Column(
            modifier = Modifier.padding(vertical = 10.dp),
            verticalArrangement = Arrangement.spacedBy(8.dp)
        ) {
            Text(
                "Run a simulated verification SMS through the native Rust OTP extractor and Circle sync pipeline to confirm end-to-end delivery.",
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
                                    lastTestSummary = "No OTP extracted (check if OTP Sync is enabled)"
                                    actions.rejectFeedback()
                                    actions.message(lastTestSummary ?: "No OTP extracted")
                                }
                            }.onFailure { err ->
                                lastTestSummary = err.message ?: "Diagnostic capture failed"
                                actions.rejectFeedback()
                                actions.message(lastTestSummary ?: "Diagnostic capture failed")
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
                    Text(if (runningTest) "Testing…" else "Test OTP Capture")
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
