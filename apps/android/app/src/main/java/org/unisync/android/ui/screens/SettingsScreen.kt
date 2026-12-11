package org.unisync.android.ui.screens

import android.content.Context
import android.content.Intent
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableLongStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.unit.dp
import androidx.core.content.FileProvider
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.unisync.android.clipboard.ClipboardFiles
import org.unisync.android.nativebridge.EngineStatus
import org.unisync.android.nativebridge.UniSyncBridge
import org.unisync.android.nativebridge.UpdateCheckInfo
import org.unisync.android.ui.components.AccentPicker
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
import org.unisync.android.ui.state.formatBytes
import org.unisync.android.ui.state.openUrl
import org.unisync.android.ui.theme.ThemeMode
import org.unisync.android.ui.theme.UniSyncPrefsState
import org.unisync.android.ui.theme.UniSyncSpacing
import org.unisync.android.ui.theme.UniSyncTheme
import java.io.File

private fun dirSize(file: File): Long =
    if (file.isFile) file.length() else file.listFiles()?.sumOf { dirSize(it) } ?: 0L

@Suppress("DEPRECATION")
private fun appVersion(context: Context): String = runCatching {
    context.packageManager.getPackageInfo(context.packageName, 0).versionName ?: "dev"
}.getOrElse { "dev" }

private const val SOURCE_URL = "https://github.com/prabeshbhetwal/unisync"

/** Tab 5 — Appearance, Sync, Storage, Privacy, Updates, About (DESIGN.md §9.8 IA, §10). */
@OptIn(ExperimentalLayoutApi::class)
@Composable
fun SettingsScreen(
    prefs: UniSyncPrefsState,
    status: EngineStatus?,
    actions: ClipActions,
    modifier: Modifier = Modifier,
    listState: LazyListState = rememberLazyListState()
) {
    val c = UniSyncTheme.colors
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    var relayUrlDraft by remember(prefs.relayUrl) { mutableStateOf(prefs.relayUrl) }
    var relayToken by remember { mutableStateOf("") }
    var storageBytes by remember { mutableLongStateOf(0L) }
    var cacheBytes by remember { mutableLongStateOf(0L) }
    var updateInfo by remember { mutableStateOf<UpdateCheckInfo?>(null) }
    var checkingUpdate by remember { mutableStateOf(false) }
    var installingUpdate by remember { mutableStateOf(false) }
    var editingDeviceName by remember { mutableStateOf(false) }
    var deviceNameDraft by remember(prefs.deviceName) { mutableStateOf(prefs.deviceName) }

    LaunchedEffect(Unit) {
        withContext(Dispatchers.IO) {
            storageBytes = dirSize(File(context.filesDir, "unisync-data"))
            cacheBytes = dirSize(context.cacheDir)
        }
    }

    if (editingDeviceName) {
        AlertDialog(
            onDismissRequest = { editingDeviceName = false },
            containerColor = c.surface.floating,
            titleContentColor = c.text.primary,
            textContentColor = c.text.secondary,
            shape = RoundedCornerShape(16.dp),
            title = { Text("Device name") },
            text = {
                Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    Text("Shown to other devices in your Signed Device Circle.")
                    OutlinedTextField(
                        value = deviceNameDraft,
                        onValueChange = { deviceNameDraft = it },
                        label = { Text("Device name") },
                        singleLine = true,
                        shape = RoundedCornerShape(8.dp),
                        colors = uniSyncFieldColors(),
                        modifier = Modifier.fillMaxWidth()
                    )
                }
            },
            confirmButton = {
                val trimmedDraft = deviceNameDraft.trim()
                val validDraft = trimmedDraft.isNotEmpty()
                    && trimmedDraft.toByteArray(Charsets.UTF_8).size <= 256
                    && trimmedDraft.none { it.isISOControl() }
                TextButton(
                    enabled = validDraft,
                    onClick = {
                        val clean = trimmedDraft
                        prefs.updateDeviceName(clean)
                        editingDeviceName = false
                        scope.launch {
                            val result = withContext(Dispatchers.IO) {
                                runCatching { UniSyncBridge.setDeviceName(clean) }.getOrNull()
                            }
                            val ok = result?.optBoolean("ok", false) == true
                            val err = result?.optString("error").orEmpty()
                            if (ok || err.equals("engine not started", ignoreCase = true)) {
                                actions.confirmFeedback()
                                actions.message("Device name updated")
                            } else {
                                actions.rejectFeedback()
                                actions.message(err.ifBlank { "Couldn't update device name" })
                            }
                        }
                    }
                ) { Text("Save", color = c.accent.fg) }
            },
            dismissButton = {
                TextButton(onClick = {
                    deviceNameDraft = prefs.deviceName
                    editingDeviceName = false
                }) { Text("Cancel") }
            }
        )
    }

    LazyColumn(
        state = listState,
        modifier = modifier
            .fillMaxSize()
            .imePadding(),
        contentPadding = PaddingValues(
            start = UniSyncSpacing.screen,
            end = UniSyncSpacing.screen,
            top = 8.dp,
            bottom = 32.dp
        ),
        verticalArrangement = Arrangement.spacedBy(UniSyncSpacing.sectionGap)
    ) {
        item {
            SettingsGroup("Clipboard sync", UniSyncIcons.Clipboard) {
                SettingRow(
                    title = "Automatic clipboard sync",
                    subtitle = if (prefs.automaticClipboardSync) {
                        "Automatically captures copies when Android allows it and prepares incoming text for Paste on this device."
                    } else {
                        "Off on this device. Paired history, attachment download rules, Share, Quick Settings, and manual actions stay available."
                    },
                    modifier = Modifier
                        .fillMaxWidth()
                        .toggleable(
                            value = prefs.automaticClipboardSync,
                            role = Role.Switch,
                            onValueChange = prefs::updateAutomaticClipboardSync
                        ),
                    trailing = {
                        UniSyncSwitch(
                            checked = prefs.automaticClipboardSync,
                            onCheckedChange = null
                        )
                    }
                )
            }
        }

        item {
            SettingsGroup("Clipboard downloads", UniSyncIcons.Lazy) {
                ClipboardDownloadControls(automaticClipboardSync = prefs.automaticClipboardSync)
            }
        }

        item {
            SettingsGroup("Appearance", UniSyncIcons.Dark) {
                Column(Modifier.padding(vertical = 8.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
                    Text("Theme", style = MaterialTheme.typography.labelLarge, color = c.text.primary)
                    SegmentedControl(
                        options = ThemeMode.entries.toList(),
                        selected = prefs.themeMode,
                        label = { it.label },
                        onSelect = prefs::updateThemeMode,
                        icon = {
                            when (it) {
                                ThemeMode.SYSTEM -> UniSyncIcons.SystemTheme
                                ThemeMode.DARK -> UniSyncIcons.Dark
                                ThemeMode.LIGHT -> UniSyncIcons.Light
                            }
                        },
                        modifier = Modifier.fillMaxWidth()
                    )
                    Text("Accent", style = MaterialTheme.typography.labelLarge, color = c.text.primary)
                    AccentPicker(selected = prefs.accent, onSelect = prefs::updateAccent)
                    Text(
                        "Accents look identical on every device — Material You wallpaper colors are intentionally off.",
                        style = MaterialTheme.typography.bodySmall,
                        color = c.text.tertiary
                    )
                }
            }
        }

        item {
            SettingsGroup("Sync", UniSyncIcons.Circle) {
                SettingRow(
                    title = "Local-only deletes",
                    subtitle = "Removing a clip here won't remove it from your other devices.",
                    trailing = { UniSyncSwitch(prefs.localOnlyDeletes, prefs::updateLocalOnlyDeletes) }
                )
                SettingsDivider()
                Column(Modifier.padding(vertical = 12.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        horizontalArrangement = Arrangement.SpaceBetween
                    ) {
                        Text("Offline relay (optional)", style = MaterialTheme.typography.bodyLarge, color = c.text.primary)
                        if (prefs.relayActive) {
                            UniSyncPill("Active", style = PillStyle.INFO, icon = UniSyncIcons.CloudLock)
                        }
                    }
                    Text(
                        "Your own self-hosted relay. It only ever sees ciphertext. Tokens are encrypted with Android Keystore.",
                        style = MaterialTheme.typography.bodySmall,
                        color = c.text.secondary
                    )
                    OutlinedTextField(
                        value = relayUrlDraft,
                        onValueChange = { relayUrlDraft = it },
                        label = { Text("Relay URL") },
                        singleLine = true,
                        shape = RoundedCornerShape(8.dp),
                        colors = uniSyncFieldColors(),
                        modifier = Modifier.fillMaxWidth()
                    )
                    OutlinedTextField(
                        value = relayToken,
                        onValueChange = { relayToken = it },
                        label = { Text("Access token") },
                        placeholder = if (prefs.hasRelayToken) {
                            { Text("Token saved (encrypted)") }
                        } else null,
                        singleLine = true,
                        visualTransformation = PasswordVisualTransformation(),
                        shape = RoundedCornerShape(8.dp),
                        colors = uniSyncFieldColors(),
                        modifier = Modifier.fillMaxWidth()
                    )
                    FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                        OutlinedButton(
                            onClick = {
                                val trimmedUrl = relayUrlDraft.trim()
                                val enteredToken = relayToken.trim()
                                scope.launch {
                                    val saved = withContext(Dispatchers.IO) {
                                        if (trimmedUrl.isEmpty()) {
                                            prefs.updateRelayUrl("")
                                            prefs.updateRelayToken("")
                                            val ok = runCatching {
                                                UniSyncBridge.configureRelay("", "").optBoolean("ok", true)
                                            }.getOrDefault(false)
                                            prefs.updateRelayActive(false)
                                            ok to "Relay disabled"
                                        } else {
                                            val effectiveToken = if (enteredToken.isNotEmpty()) {
                                                if (!prefs.updateRelayToken(enteredToken)) {
                                                    return@withContext false to "Couldn't encrypt relay token in Android Keystore"
                                                }
                                                enteredToken
                                            } else {
                                                prefs.readRelayToken()
                                            }
                                            prefs.updateRelayUrl(trimmedUrl)
                                            val ok = runCatching {
                                                UniSyncBridge.configureRelay(trimmedUrl, effectiveToken).optBoolean("ok", true)
                                            }.getOrDefault(false)
                                            prefs.updateRelayActive(ok)
                                            ok to if (ok) "Relay saved" else "Couldn't apply relay"
                                        }
                                    }
                                    relayToken = ""
                                    if (saved.first) actions.confirmFeedback() else actions.rejectFeedback()
                                    actions.message(saved.second)
                                }
                            },
                            modifier = Modifier.heightIn(min = 48.dp)
                        ) { Text("Save relay") }

                        if (prefs.relayUrl.isNotBlank() || prefs.hasRelayToken) {
                            TextButton(
                                onClick = {
                                    relayUrlDraft = ""
                                    relayToken = ""
                                    scope.launch {
                                        withContext(Dispatchers.IO) {
                                            prefs.updateRelayUrl("")
                                            prefs.updateRelayToken("")
                                            prefs.updateRelayActive(false)
                                            runCatching { UniSyncBridge.configureRelay("", "") }
                                        }
                                        actions.message("Relay cleared")
                                    }
                                },
                                modifier = Modifier.heightIn(min = 48.dp)
                            ) { Text("Clear", color = c.status.danger.fg) }
                        }
                    }
                }
            }
        }

        item {
            SettingsGroup("Storage", UniSyncIcons.Storage) {
                SettingRow(
                    title = "Encrypted history",
                    subtitle = "Stored only on this phone, encrypted at rest.",
                    trailing = { UniSyncPill(formatBytes(storageBytes), uppercase = false) }
                )
                SettingsDivider()
                SettingRow(
                    title = "Clear temporary files",
                    subtitle = "Shared and downloaded files cached by UniSync (${formatBytes(cacheBytes)}).",
                    onClick = {
                        scope.launch {
                            ClipboardFiles.clearTemporaryFiles(
                                context = context,
                                skipActiveTransfers = true,
                                skipPendingUpdates = true
                            )
                            cacheBytes = withContext(Dispatchers.IO) { dirSize(context.cacheDir) }
                            actions.confirmFeedback()
                            actions.message("Temporary files cleared")
                        }
                    }
                )
            }
        }

        item {
            SettingsGroup("Privacy", UniSyncIcons.Privacy) {
                SettingRow(
                    title = "Capture clipboard when UniSync opens",
                    subtitle = if (prefs.automaticClipboardSync) {
                        "Reads your clipboard when UniSync opens or is in focus."
                    } else {
                        "Paused while Automatic clipboard sync is off on this device."
                    },
                    trailing = {
                        UniSyncSwitch(
                            checked = prefs.autoCaptureOnOpen,
                            onCheckedChange = prefs::updateAutoCaptureOnOpen,
                            enabled = prefs.automaticClipboardSync
                        )
                    }
                )
                SettingsDivider()
                SettingRow(
                    title = "Skip sensitive items",
                    subtitle = "Passwords and items marked sensitive are never stored. Always on.",
                    trailing = { UniSyncSwitch(checked = true, onCheckedChange = null, enabled = false) }
                )
                SettingsDivider()
                SettingRow(
                    title = "Link previews",
                    subtitle = "Off — UniSync never contacts sites unless you enable previews.",
                    trailing = { UniSyncPill("Off") }
                )
            }
        }

        item {
            SettingsGroup("Software Updates (Sparkle)", UniSyncIcons.Lazy) {
                Column(
                    modifier = Modifier.padding(vertical = 8.dp),
                    verticalArrangement = Arrangement.spacedBy(10.dp)
                ) {
                    SettingRow(
                        title = "Sparkle Appcast 2.0 (Ed25519)",
                        subtitle = "Installed v${appVersion(context)} · Signed APK verification",
                        trailing = { UniSyncPill("v${appVersion(context)}", uppercase = false) }
                    )
                    FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                        OutlinedButton(
                            onClick = {
                                checkingUpdate = true
                                scope.launch(Dispatchers.IO) {
                                    val res = UniSyncBridge.checkForUpdates()
                                    withContext(Dispatchers.Main) {
                                        checkingUpdate = false
                                        res.onSuccess { info ->
                                            updateInfo = info
                                            actions.message(
                                                if (info.updateAvailable) "Update available: v${info.latestVersion}"
                                                else "UniSync is up to date (v${info.currentVersion})"
                                            )
                                        }.onFailure { err ->
                                            actions.rejectFeedback()
                                            actions.message("Update check failed: ${err.message}")
                                        }
                                    }
                                }
                            },
                            enabled = !checkingUpdate && !installingUpdate,
                            modifier = Modifier.heightIn(min = 48.dp)
                        ) { Text(if (checkingUpdate) "Checking…" else "Check for Updates") }

                        val info = updateInfo
                        if (info != null && info.updateAvailable) {
                            Button(
                                onClick = {
                                    installingUpdate = true
                                    scope.launch(Dispatchers.IO) {
                                        val updateDir = File(context.cacheDir, "updates").apply { mkdirs() }
                                        val res = runCatching {
                                            UniSyncBridge.downloadVerifiedUpdate(updateDir.absolutePath)
                                        }.getOrNull()
                                        withContext(Dispatchers.Main) {
                                            installingUpdate = false
                                            if (res?.optBoolean("ok", false) == true) {
                                                val apkPath = res.optJSONObject("data")?.optString("path").orEmpty()
                                                if (apkPath.isNotBlank()) {
                                                    val apkFile = File(apkPath)
                                                    val contentUri = FileProvider.getUriForFile(
                                                        context,
                                                        "${context.packageName}.fileprovider",
                                                        apkFile
                                                    )
                                                    val installIntent = Intent(Intent.ACTION_VIEW).apply {
                                                        setDataAndType(contentUri, "application/vnd.android.package-archive")
                                                        addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
                                                        addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
                                                    }
                                                    runCatching { context.startActivity(installIntent) }
                                                        .onFailure { actions.message("Open installer failed: ${it.message}") }
                                                }
                                            } else {
                                                actions.rejectFeedback()
                                                actions.message(res?.optString("error", "Verification failed") ?: "Verification failed")
                                            }
                                        }
                                    }
                                },
                                enabled = !installingUpdate,
                                colors = ButtonDefaults.buttonColors(
                                    containerColor = c.accent.solid,
                                    contentColor = c.accent.onSolid
                                ),
                                modifier = Modifier.heightIn(min = 48.dp)
                            ) { Text(if (installingUpdate) "Verifying…" else "Install v${info.latestVersion}") }
                        }
                    }
                    updateInfo?.releaseNotes?.takeIf { it.isNotBlank() }?.let { notes ->
                        Text(notes, style = MaterialTheme.typography.bodySmall, color = c.text.secondary)
                    }
                }
            }
        }

        item {
            SettingsGroup("About UniSync", UniSyncIcons.Info) {
                SettingRow(title = "Version", trailing = { UniSyncPill(appVersion(context), uppercase = false) })
                SettingsDivider()
                SettingRow(
                    title = "This device",
                    subtitle = prefs.deviceName.ifBlank { status?.deviceName?.ifBlank { null } ?: "Starting…" },
                    onClick = {
                        deviceNameDraft = prefs.deviceName
                        editingDeviceName = true
                    },
                    trailing = { UniSyncPill("Rename", style = PillStyle.ACCENT, uppercase = false) }
                )
                SettingsDivider()
                SettingRow(
                    title = "100% Free & Open Source",
                    subtitle = "Licensed GPL-3.0-or-later. No accounts, no ads, no tracking, nothing gated.",
                    trailing = { UniSyncPill("GPL-3.0-or-later", uppercase = false) }
                )
                SettingsDivider()
                SettingRow(
                    title = "Source code",
                    subtitle = SOURCE_URL.removePrefix("https://"),
                    onClick = { openUrl(context, SOURCE_URL) }
                )
                Spacer(Modifier.height(4.dp))
            }
        }
    }
}
