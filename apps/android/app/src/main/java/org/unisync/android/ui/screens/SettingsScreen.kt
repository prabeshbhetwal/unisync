package org.unisync.android.ui.screens

import android.content.ClipData
import android.content.Context
import android.content.Intent
import android.net.Uri
import android.provider.Settings
import android.widget.Toast
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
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
import androidx.compose.foundation.lazy.LazyItemScope
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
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
import androidx.compose.runtime.mutableLongStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.rotate
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.unit.dp
import androidx.core.content.FileProvider
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LifecycleEventEffect
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.unisync.android.R
import org.unisync.android.clipboard.ClipboardFiles
import org.unisync.android.clipboard.canReadNewScreenshots
import org.unisync.android.clipboard.ScreenshotStatus
import org.unisync.android.clipboard.screenshotPermissions
import org.unisync.android.nativebridge.EngineStatus
import org.unisync.android.nativebridge.OtpConfig
import org.unisync.android.nativebridge.UniSyncBridge
import org.unisync.android.nativebridge.UpdateCheckInfo
import org.unisync.android.service.BatteryOptimizationHelper
import org.unisync.android.service.UniSyncForegroundService
import org.unisync.android.ui.components.LocalDockInset
import org.unisync.android.ui.components.AccentPicker
import org.unisync.android.ui.components.ConfirmDialog
import org.unisync.android.ui.components.PillStyle
import org.unisync.android.ui.components.SegmentedControl
import org.unisync.android.ui.components.SettingRow
import org.unisync.android.ui.components.SwitchRow
import org.unisync.android.ui.components.SettingsDivider
import org.unisync.android.ui.components.SettingsGroup
import org.unisync.android.ui.components.UniSyncIconButton
import org.unisync.android.ui.components.UniSyncIcons
import org.unisync.android.ui.components.UniSyncPill
import org.unisync.android.ui.components.UniSyncSwitch
import org.unisync.android.ui.components.uniSyncFieldColors
import org.unisync.android.ui.state.ClipActions
import org.unisync.android.ui.state.UpdateDownload
import androidx.compose.runtime.DisposableEffect
import org.unisync.android.ui.state.clearRelay
import org.unisync.android.ui.state.formatBytes
import org.unisync.android.ui.state.openUrl
import org.unisync.android.ui.state.sameRelayServer
import org.unisync.android.ui.state.saveRelay
import org.unisync.android.ui.theme.EdgeTimelineSide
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

// Position of the Software Updates group in the settings list (search field is item 0).
internal const val SOFTWARE_UPDATES_SECTION = "Software updates"

internal fun softwareUpdatesIndex(sectionTitles: List<String>): Int =
    sectionTitles.indexOf(SOFTWARE_UPDATES_SECTION)

private data class SettingsListItem(val key: String, val content: @Composable LazyItemScope.() -> Unit)

private const val SOURCE_URL = "https://github.com/prabeshbhetwal/unisync"

/**
 * Settings — searchable, OS-honest Android settings (PRO-86 Wave 2).
 *
 * Only real settings live here: inline Paper/Graphite theme, inline accent swatches,
 * inline device name, clipboard & sync rules, capture & background, verification codes
 * & email, spaces & privacy, storage & encrypted backup, opt-in paired computers, and
 * the signed-APK software update flow.
 */
@OptIn(ExperimentalLayoutApi::class)
@Composable
fun SettingsScreen(
    prefs: UniSyncPrefsState,
    status: EngineStatus?,
    actions: ClipActions,
    modifier: Modifier = Modifier,
    otpConfig: OtpConfig = OtpConfig(),
    onOtpConfigUpdated: (OtpConfig) -> Unit = {},
    onOpenCodes: () -> Unit = {},
    showCodeSetup: Boolean = false,
    onCodeSetupOpened: () -> Unit = {},
    onWorkspace: (org.unisync.android.ui.WorkspacePage) -> Unit = {},
    onCaptureSettings: () -> Unit = {},
    onOpenDevices: () -> Unit = {},
    initialUpdate: UpdateCheckInfo? = null,
    showSoftwareUpdates: Boolean = false,
    onSoftwareUpdatesOpened: () -> Unit = {},
    onUpdateChecked: (UpdateCheckInfo) -> Unit = {},
    listState: LazyListState = rememberLazyListState()
) {
    val c = UniSyncTheme.colors
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    var relayUrlDraft by remember(prefs.relayUrl) { mutableStateOf(prefs.relayUrl) }
    var relayToken by remember { mutableStateOf("") }
    var confirmClearRelay by remember(prefs.relayUrl) { mutableStateOf(false) }
    var relayBusy by remember { mutableStateOf(false) }
    var storageBytes by remember { mutableLongStateOf(0L) }
    var cacheBytes by remember { mutableLongStateOf(0L) }
    val updateInfo = initialUpdate
    var checkingUpdate by remember { mutableStateOf(false) }
    val installingUpdate = UpdateDownload.running
    var pendingInstallApkPath by rememberSaveable { mutableStateOf<String?>(null) }
    var pendingInstallVersion by rememberSaveable { mutableStateOf<String?>(null) }
    var editingDeviceName by remember { mutableStateOf(false) }
    var deviceNameDraft by remember(prefs.deviceName) { mutableStateOf(prefs.deviceName) }
    var advancedExpanded by rememberSaveable { mutableStateOf(false) }
    var batteryCheckTick by remember { mutableIntStateOf(0) }
    LifecycleEventEffect(Lifecycle.Event.ON_RESUME) {
        batteryCheckTick++
    }
    val batteryUnrestricted = remember(batteryCheckTick, context) {
        BatteryOptimizationHelper.isIgnoringBatteryOptimizations(context)
    }
    val isSamsungDevice = remember { BatteryOptimizationHelper.isSamsungDevice() }

    fun submitRelay(clear: Boolean) {
        if (relayBusy) return
        val url = relayUrlDraft.trim()
        val token = relayToken.trim()
        relayBusy = true
        scope.launch {
            try {
                val result = withContext(Dispatchers.IO) {
                    if (clear) clearRelay(prefs) else saveRelay(prefs, url, token)
                }
                relayToken = ""
                if (clear && prefs.relayUrl.isBlank()) relayUrlDraft = ""
                if (result.ok) actions.confirmFeedback() else actions.rejectFeedback()
                actions.message(result.message)
            } finally {
                relayBusy = false
            }
        }
    }
    if (confirmClearRelay) {
        ConfirmDialog(
            title = "Clear saved relay?",
            text = "This removes the relay address and saved access token from this device. You’ll need them again to reconnect.",
            confirmLabel = "Clear relay",
            enabled = !relayBusy,
            onConfirm = { submitRelay(clear = true) },
            onDismiss = { confirmClearRelay = false }
        )
    }

    fun launchVerifiedApkInstaller(apkFile: File): Boolean {
        if (!apkFile.isFile) {
            pendingInstallApkPath = null
            pendingInstallVersion = null
            actions.rejectFeedback()
            actions.message("Downloaded update file is missing. Tap Install to try again.")
            return false
        }
        val contentUri = runCatching {
            FileProvider.getUriForFile(context, "${context.packageName}.fileprovider", apkFile)
        }.getOrElse { err ->
            actions.rejectFeedback()
            actions.message("Couldn't prepare installer package: ${err.message}")
            return false
        }
        val installIntent = Intent(Intent.ACTION_VIEW).apply {
            setDataAndType(contentUri, "application/vnd.android.package-archive")
            clipData = ClipData.newRawUri("UniSync update", contentUri)
            addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
            addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
        }
        return runCatching {
            context.startActivity(installIntent)
            true
        }.getOrElse { err ->
            actions.rejectFeedback()
            actions.message("Couldn't open Android installer: ${err.message}")
            false
        }
    }

    val unknownSourcesLauncher = rememberLauncherForActivityResult(
        contract = ActivityResultContracts.StartActivityForResult()
    ) {
        val pendingPath = pendingInstallApkPath ?: return@rememberLauncherForActivityResult
        if (context.packageManager.canRequestPackageInstalls()) {
            if (launchVerifiedApkInstaller(File(pendingPath))) {
                pendingInstallApkPath = null
                pendingInstallVersion = null
            }
        } else {
            actions.message("Enable “Install unknown apps” for UniSync to install this update.")
        }
    }

    fun installVerifiedApkOrRequestPermission(apkFile: File, version: String) {
        if (!context.packageManager.canRequestPackageInstalls()) {
            pendingInstallApkPath = apkFile.absolutePath
            pendingInstallVersion = version
            actions.message("Allow UniSync to install updates in Settings, then return here.")
            val permissionIntent = Intent(
                Settings.ACTION_MANAGE_UNKNOWN_APP_SOURCES,
                Uri.parse("package:${context.packageName}")
            )
            runCatching { unknownSourcesLauncher.launch(permissionIntent) }
                .onFailure {
                    actions.rejectFeedback()
                    actions.message("Open Android Settings → Apps → UniSync → Install unknown apps to continue.")
                }
            return
        }
        if (launchVerifiedApkInstaller(apkFile)) {
            pendingInstallApkPath = null
            pendingInstallVersion = null
        }
    }

    DisposableEffect(Unit) {
        UpdateDownload.settingsVisible = true
        onDispose { UpdateDownload.settingsVisible = false }
    }
    LaunchedEffect(UpdateDownload.ready) {
        val ready = UpdateDownload.ready ?: return@LaunchedEffect
        UpdateDownload.ready = null
        installVerifiedApkOrRequestPermission(ready.apk, ready.version)
    }
    LaunchedEffect(UpdateDownload.error) {
        val error = UpdateDownload.error ?: return@LaunchedEffect
        UpdateDownload.error = null
        actions.rejectFeedback()
        actions.message(error)
    }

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
                    Text("Shown on your other paired devices.")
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
                    && trimmedDraft.encodeToByteArray().size <= 256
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

    var searchQuery by rememberSaveable { mutableStateOf("") }
    LaunchedEffect(showCodeSetup) {
        if (showCodeSetup) {
            searchQuery = "Verification codes"
            listState.scrollToItem(0)
            onCodeSetupOpened()
        }
    }

    val sections = buildList {
        add(SettingsListItem("settings-search") {
            OutlinedTextField(
                value = searchQuery,
                onValueChange = { searchQuery = it },
                label = { Text("Search settings") },
                leadingIcon = { Icon(UniSyncIcons.Search, contentDescription = null) },
                trailingIcon = if (searchQuery.isNotEmpty()) {
                    { UniSyncIconButton(UniSyncIcons.Close, "Clear search", { searchQuery = "" }) }
                } else null,
                singleLine = true,
                shape = RoundedCornerShape(8.dp),
                colors = uniSyncFieldColors(),
                modifier = Modifier.fillMaxWidth()
            )
        })
        fun group(title: String, vararg labels: String, content: @Composable LazyItemScope.() -> Unit) {
            if (settingsSearchMatches(searchQuery, title, *labels)) {
                add(SettingsListItem(title, content))
            }
        }

        group("Appearance", "Theme", "Light", "Dark", "System", "Accent", "Color", "Blue", "Teal", "Sky", "Violet", "Green", "Amber") {
            SettingsGroup("Appearance", UniSyncIcons.Dark) {
                Column(Modifier.padding(vertical = 8.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
                    Text("Theme", style = MaterialTheme.typography.labelLarge, color = c.text.primary)
                    SegmentedControl(
                        options = ThemeMode.entries.toList(),
                        selected = prefs.themeMode,
                        label = {
                            when (it) {
                                ThemeMode.SYSTEM -> "System"
                                ThemeMode.LIGHT -> "Light"
                                ThemeMode.DARK -> "Dark"
                            }
                        },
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
                }
            }
        }

        group("This device", "Device name", "Rename") {
            SettingsGroup("This device", UniSyncIcons.Phone) {
                SettingRow(
                    title = "Device name",
                    subtitle = prefs.deviceName.ifBlank { status?.deviceName?.ifBlank { null } ?: "Starting…" },
                    onClick = {
                        deviceNameDraft = prefs.deviceName
                        editingDeviceName = true
                    },
                    trailing = { UniSyncPill("Rename", style = PillStyle.ACCENT, uppercase = false) }
                )
            }
        }

        group("Clipboard & sync rules", "Automatic clipboard sync", "Put new copies on this phone's clipboard",
            "Capture clipboard when UniSync opens", "Local-only deletes", "Scroll indicator", "Incoming copies",
            "Ask before deleting a clip", "Confirm deletion", "Delete only on this device",
            "Screenshots", "Share screenshots", "Copy screenshots", "Photo access") {
            SettingsGroup("Clipboard & sync rules", UniSyncIcons.Clipboard) {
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
                SettingRow(
                    title = "Put new copies on this phone's clipboard",
                    subtitle = when {
                        !prefs.automaticClipboardSync -> "Paused while Automatic clipboard sync is off on this device."
                        prefs.pasteIncomingClips -> "Text copied on your other devices is ready to paste here, even when UniSync isn't on screen. It replaces what is on this phone's clipboard, including something you just copied here."
                        else -> "New text is announced quietly, with a Copy button."
                    },
                    modifier = Modifier
                        .fillMaxWidth()
                        .toggleable(
                            value = prefs.pasteIncomingClips,
                            enabled = prefs.automaticClipboardSync,
                            role = Role.Switch,
                            onValueChange = prefs::updatePasteIncomingClips
                        ),
                    trailing = {
                        UniSyncSwitch(
                            checked = prefs.pasteIncomingClips,
                            onCheckedChange = null,
                            enabled = prefs.automaticClipboardSync
                        )
                    }
                )
                SwitchRow(
                    title = "Capture clipboard when UniSync opens",
                    subtitle = if (prefs.automaticClipboardSync) {
                        "Reads your clipboard when UniSync opens or is in focus."
                    } else {
                        "Paused while Automatic clipboard sync is off on this device."
                    },
                    checked = prefs.autoCaptureOnOpen,
                    onCheckedChange = prefs::updateAutoCaptureOnOpen,
                    enabled = prefs.automaticClipboardSync
                )
                SettingsDivider()
                SwitchRow(
                    title = "Ask before deleting a clip",
                    subtitle = "Pinned clips and multiple clips always ask.",
                    checked = prefs.confirmClipDelete,
                    onCheckedChange = prefs::updateConfirmClipDelete
                )
                SwitchRow(
                    title = "Delete only on this device",
                    subtitle = if (prefs.localOnlyDeletes) "Your other devices keep their copies."
                        else "Deleting a clip also removes synced copies from paired devices.",
                    checked = prefs.localOnlyDeletes,
                    onCheckedChange = prefs::updateLocalOnlyDeletes
                )
                SettingsDivider()
                ScreenshotSettings(prefs)
                SettingsDivider()
                Column(Modifier.padding(vertical = 8.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    Text("Scroll indicator", style = MaterialTheme.typography.labelLarge, color = c.text.primary)
                    Text(
                        "Choose which edge shows your position while scrolling through Clips.",
                        style = MaterialTheme.typography.bodySmall,
                        color = c.text.secondary
                    )
                    SegmentedControl(
                        options = EdgeTimelineSide.entries.toList(),
                        selected = prefs.edgeTimelineSide,
                        label = { it.label },
                        onSelect = prefs::updateEdgeTimelineSide,
                        modifier = Modifier.fillMaxWidth()
                    )
                }
            }
        }

        group("Clipboard downloads", "Automatic downloads", "Attachment size limit", "Download rules", "Files", "Attachments") {
            SettingsGroup("Clipboard downloads", UniSyncIcons.Lazy) {
                ClipboardDownloadControls(automaticClipboardSync = prefs.automaticClipboardSync)
            }
        }

        group("Capture & background", "Capture methods", "Keyboard", "Quick Settings", "Shizuku", "Foreground", "Background battery", "App battery usage", "Doze", "Unrestricted", "Optimized") {
            SettingsGroup("Capture & background", UniSyncIcons.Capture) {
                SettingRow(
                    "Capture methods",
                    subtitle = "Foreground Sync Service, Quick Settings Tile, UniSync Clipboard Keyboard and optional Shizuku capture",
                    onClick = onCaptureSettings
                )
                SettingsDivider()
                SettingRow(
                    title = stringResource(R.string.settings_battery_title),
                    subtitle = when {
                        batteryUnrestricted ->
                            "Unrestricted. Android won’t delay codes to save battery."
                        isSamsungDevice ->
                            "Optimized · For fewer delays, set App battery usage to Unrestricted and add UniSync to Never auto sleeping apps."
                        else ->
                            "Optimized · Android Doze may delay incoming clips, file transfers, and Team offers while the screen is off."
                    },
                    onClick = {
                        if (!BatteryOptimizationHelper.launchExemptionFlow(context)) {
                            actions.rejectFeedback()
                            actions.message("Open Android Settings → Apps → UniSync → Battery and choose Unrestricted.")
                        }
                    },
                    trailing = {
                        UniSyncPill(
                            text = stringResource(
                                if (batteryUnrestricted) R.string.settings_battery_unrestricted
                                else R.string.settings_battery_optimized
                            ),
                            style = if (batteryUnrestricted) PillStyle.SUCCESS else PillStyle.WARNING,
                            icon = UniSyncIcons.Battery,
                            uppercase = false
                        )
                    }
                )
            }
        }

        group("Verification codes", "Find verification codes", "Auto-copy incoming codes", "Delete codes after pasting",
            "Hide codes until you show them", "Keep codes for", "Clear the clipboard when a code expires", "Capture reliability",
            "Read codes from notifications", "Your own rules", "Read codes from SMS", "Test code", "Muted senders") {
            OtpSettingsSection(
                prefs = prefs,
                otpConfig = otpConfig,
                onOtpConfigUpdated = onOtpConfigUpdated,
                actions = actions,
                onOpenCodes = onOpenCodes
            )
        }

        group("Email codes", "IMAP", "Verification") {
            SettingsGroup("Email codes", UniSyncIcons.Email) {
                SettingRow("Email codes", subtitle = "Manage optional IMAP verification codes",
                    onClick = { onWorkspace(org.unisync.android.ui.WorkspacePage.MAIL) })
            }
        }

        group("Spaces & privacy", "Work Safe", "Arrival banners", "Fetch link titles", "Link previews", "Sensitive items skipped", "Passwords") {
            SettingsGroup("Spaces & privacy", UniSyncIcons.Privacy) {
                SettingRow("Spaces", subtitle = "Personal, Work, Work Safe and routing rules",
                    onClick = { onWorkspace(org.unisync.android.ui.WorkspacePage.SPACES) })
                SettingsDivider()
                SwitchRow(
                    title = "Arrival banners",
                    subtitle = "Show a banner in UniSync when another device sends a clip.",
                    checked = prefs.remoteArrivals,
                    onCheckedChange = prefs::updateRemoteArrivals
                )
                SwitchRow(
                    title = "Fetch link titles",
                    subtitle = "Visit eligible public URLs when you copy them. The site sees your network address and the title can sync with the clip.",
                    checked = prefs.linkPreviews,
                    onCheckedChange = { enabled ->
                        scope.launch {
                            val result = withContext(Dispatchers.IO) {
                                runCatching {
                                    UniSyncBridge.workspace("workspace.linkPreviews", org.json.JSONObject().put("enabled", enabled))
                                }
                            }
                            if (result.isSuccess) prefs.updateLinkPreviews(enabled)
                            else actions.message("Couldn’t change link previews")
                        }
                    }
                )
                SettingsDivider()
                SettingRow(
                    title = "Sensitive items skipped",
                    subtitle = "UniSync skips clips the source app marks as sensitive. Apps don’t always mark passwords.",
                    trailing = { UniSyncPill("Protected", style = PillStyle.SUCCESS, uppercase = false) }
                )
            }
        }

        group("Storage & backup", "Encrypted backup", "Encrypted history", "Retention", "Clear temporary files", "Cache", "Transfers") {
            SettingsGroup("Storage & backup", UniSyncIcons.Storage) {
                SettingRow("Storage & transfers", subtitle = "Retention, cleanup and completed transfers",
                    onClick = { onWorkspace(org.unisync.android.ui.WorkspacePage.STORAGE) })
                SettingRow("Encrypted backup", subtitle = "Export or restore clipboard history",
                    onClick = { onWorkspace(org.unisync.android.ui.WorkspacePage.BACKUP) })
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

        group("Paired computers", "Remote", "Mac", "PC", "Linux", "Startup", "Hotkeys") {
            SettingsGroup("Paired computers", UniSyncIcons.Computer) {
                SettingRow(
                    "Paired computers",
                    subtitle = "Opt-in remote controls for your personal Mac, PC or Linux machines",
                    onClick = { onWorkspace(org.unisync.android.ui.WorkspacePage.COMPUTERS) })
            }
        }

        group(SOFTWARE_UPDATES_SECTION, "Update", "Version", "Install") {
            SettingsGroup("Software updates", UniSyncIcons.Lazy) {
                Column(
                    modifier = Modifier.padding(vertical = 8.dp),
                    verticalArrangement = Arrangement.spacedBy(10.dp)
                ) {
                    SettingRow(
                        title = "UniSync",
                        subtitle = "Installed version v${appVersion(context)}"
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
                                            onUpdateChecked(info)
                                            if (pendingInstallVersion != info.latestVersion) {
                                                pendingInstallApkPath = null
                                                pendingInstallVersion = null
                                            }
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
                                    val cachedPath = pendingInstallApkPath
                                    if (cachedPath != null &&
                                        pendingInstallVersion == info.latestVersion &&
                                        File(cachedPath).isFile
                                    ) {
                                        installVerifiedApkOrRequestPermission(File(cachedPath), info.latestVersion)
                                    } else {
                                        UpdateDownload.start(context, info.latestVersion)
                                    }
                                },
                                enabled = !installingUpdate,
                                colors = ButtonDefaults.buttonColors(
                                    containerColor = c.accent.solid,
                                    contentColor = c.accent.onSolid
                                ),
                                modifier = Modifier.heightIn(min = 48.dp)
                            ) { Text(if (installingUpdate) "Downloading & verifying…" else "Install v${info.latestVersion}") }
                        }
                    }
                    updateInfo?.releaseNotes?.takeIf { it.isNotBlank() }?.let { notes ->
                        Text(notes, style = MaterialTheme.typography.bodySmall, color = c.text.secondary)
                    }
                }
            }
        }

        group("Devices", "Pair a device", "Scan QR code", "Enter a PIN", "Link my devices") {
            SettingsGroup("Devices", UniSyncIcons.Phone) {
                SettingRow("Devices", subtitle = "Pair and manage your own devices", onClick = onOpenDevices)
            }
        }

        group("About", "Free & open source", "License", "Source code") {
            SettingsGroup("About UniSync", UniSyncIcons.Info) {
                SettingRow(
                    title = "Free & open source",
                    subtitle = "No accounts, no ads, no tracking.",
                    trailing = { UniSyncPill("GPL-3.0", uppercase = false) }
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

        group("Advanced", "Custom relay server", "Relay URL", "Access token", "Save relay", "Clear relay", "Self-hosted") {
            SettingsGroup("Advanced", UniSyncIcons.Settings) {
                SettingRow(
                    title = "Custom relay server",
                    subtitle = if (prefs.relayActive) "Your self-hosted relay is set up." else "Optional self-hosted relay for offline syncing.",
                    onClick = { advancedExpanded = !advancedExpanded },
                    trailing = {
                        Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                            if (prefs.relayActive) {
                                UniSyncPill("Active", style = PillStyle.INFO, icon = UniSyncIcons.CloudLock)
                            }
                            Icon(
                                UniSyncIcons.Expand,
                                contentDescription = if (advancedExpanded) "Collapse" else "Expand",
                                tint = c.text.secondary,
                                modifier = Modifier.rotate(if (advancedExpanded) 180f else 0f)
                            )
                        }
                    }
                )
                if (advancedExpanded || searchQuery.isNotBlank()) {
                    SettingsDivider()
                    Column(Modifier.padding(vertical = 12.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                        Text(
                            "Your relay only sees encrypted data. Access tokens are encrypted on this device.",
                            style = MaterialTheme.typography.bodySmall,
                            color = c.text.secondary
                        )
                        OutlinedTextField(
                            value = relayUrlDraft,
                            enabled = !relayBusy,
                            onValueChange = { relayUrlDraft = it },
                            label = { Text("Relay URL") },
                            singleLine = true,
                            shape = RoundedCornerShape(8.dp),
                            colors = uniSyncFieldColors(),
                            modifier = Modifier.fillMaxWidth()
                        )
                        val reusesToken = prefs.hasRelayToken && sameRelayServer(prefs.relayUrl, relayUrlDraft)
                        OutlinedTextField(
                            value = relayToken,
                            enabled = !relayBusy,
                            onValueChange = { relayToken = it },
                            label = { Text("Access token (optional)") },
                            placeholder = if (reusesToken) {
                                { Text("Token saved") }
                            } else null,
                            supportingText = if (prefs.hasRelayToken && !reusesToken && relayUrlDraft.isNotBlank()) {
                                { Text("This is a different server. Enter its token if it needs one.") }
                            } else null,
                            singleLine = true,
                            visualTransformation = PasswordVisualTransformation(),
                            shape = RoundedCornerShape(8.dp),
                            colors = uniSyncFieldColors(),
                            modifier = Modifier.fillMaxWidth()
                        )
                        OutlinedButton(
                            enabled = !relayBusy && relayUrlDraft.isNotBlank(),
                            onClick = { submitRelay(clear = false) },
                            modifier = Modifier.heightIn(min = 48.dp)
                        ) { Text("Save relay") }
                        if (prefs.relayUrl.isNotBlank() || prefs.hasRelayToken) {
                            SettingsDivider()
                            TextButton(
                                onClick = { confirmClearRelay = true },
                                enabled = !relayBusy,
                                modifier = Modifier.heightIn(min = 48.dp),
                                colors = ButtonDefaults.textButtonColors(contentColor = c.status.danger.fg)
                            ) {
                                Icon(UniSyncIcons.Delete, contentDescription = null)
                                Text("Clear relay…", Modifier.padding(start = 8.dp))
                            }
                        }
                    }
                }
            }
        }
        if (size == 1) add(SettingsListItem("settings-empty") {
            Text("No settings match your search.", style = MaterialTheme.typography.bodyMedium)
            TextButton(onClick = { searchQuery = "" }) { Text("Clear search") }
        })
    }
    LaunchedEffect(showSoftwareUpdates, searchQuery) {
        if (!showSoftwareUpdates) return@LaunchedEffect
        if (searchQuery.isNotEmpty()) {
            searchQuery = ""
            return@LaunchedEffect
        }
        val index = softwareUpdatesIndex(sections.map { it.key })
        if (index >= 0) listState.scrollToItem(index)
        onSoftwareUpdatesOpened()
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
            bottom = LocalDockInset.current + 20.dp
        ),
        verticalArrangement = Arrangement.spacedBy(UniSyncSpacing.sectionGap)
    ) {
        items(sections, key = { it.key }) { section ->
            section.content(this)
        }
    }
}

@Composable
internal fun ScreenshotSettings(prefs: UniSyncPrefsState) {
    val context = LocalContext.current
    val status by UniSyncForegroundService.screenshotStatus.collectAsStateWithLifecycle()
    var denied by rememberSaveable { mutableStateOf(false) }
    val permissions = rememberLauncherForActivityResult(ActivityResultContracts.RequestMultiplePermissions()) {
        denied = !canReadNewScreenshots(context)
        prefs.updateScreenshots(!denied)
    }
    LifecycleEventEffect(Lifecycle.Event.ON_RESUME) {
        if (canReadNewScreenshots(context)) {
            denied = false
        } else if (prefs.screenshots) {
            prefs.updateScreenshots(false)
            denied = true
        }
    }
    SwitchRow(
        title = "Add new screenshots to Clips",
        subtitle = when {
            !prefs.automaticClipboardSync -> "Paused while Automatic clipboard sync is off."
            prefs.screenshots -> when (status) {
                ScreenshotStatus.STARTING -> "Starting screenshot capture…"
                ScreenshotStatus.WATCHING -> "Watching for new screenshots while this phone is unlocked."
                ScreenshotStatus.WAITING_FOR_UNLOCK -> "Waiting for the phone to unlock."
                ScreenshotStatus.RETRYING -> "Couldn’t access screenshots. Retrying automatically."
                ScreenshotStatus.PAUSED -> "Capture paused. Check that Background sync is running."
            }
            else -> "Android requires full photo access. UniSync reads only new screenshots while this phone is unlocked."
        },
        checked = prefs.screenshots,
        enabled = prefs.automaticClipboardSync || prefs.screenshots,
        onCheckedChange = { enable ->
            if (enable && !canReadNewScreenshots(context)) permissions.launch(screenshotPermissions)
            else prefs.updateScreenshots(enable)
        }
    )
    if (denied) {
        SettingRow(
            title = "Open photo permissions",
            modifier = Modifier.semantics { liveRegion = LiveRegionMode.Polite },
            subtitle = "Selected photos exclude future screenshots. Allow all photos, then turn capture on here. You can also share a screenshot manually.",
            onClick = {
                runCatching {
                    context.startActivity(Intent(Settings.ACTION_APPLICATION_DETAILS_SETTINGS, Uri.parse("package:${context.packageName}")))
                }.onFailure {
                    Toast.makeText(context, "Open UniSync’s photo permissions in Android Settings.", Toast.LENGTH_LONG).show()
                }
            }
        )
    }
    if (prefs.screenshots) {
        SwitchRow(
            title = "Copy screenshots on this phone",
            subtitle = "Copy new screenshots automatically. If the capture time overlaps unlock, the image stays in Clips on this phone only.",
            checked = prefs.copyScreenshots, enabled = prefs.automaticClipboardSync || prefs.copyScreenshots,
            onCheckedChange = prefs::updateCopyScreenshots
        )
        SwitchRow(
            title = "Share screenshots with paired devices",
            subtitle = "Sync new screenshots, including any private information they contain. Leave off to keep them on this phone.",
            checked = prefs.shareScreenshots, enabled = prefs.automaticClipboardSync || prefs.shareScreenshots,
            onCheckedChange = prefs::updateShareScreenshots
        )
    }
}

internal fun settingsSearchMatches(query: String, vararg labels: String): Boolean =
    query.trim().split(Regex("\\s+")).all { word ->
        labels.any { it.contains(word, ignoreCase = true) }
    }
