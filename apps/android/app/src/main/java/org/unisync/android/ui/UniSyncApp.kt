package org.unisync.android.ui

import android.app.Activity
import android.content.Intent
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.animation.Crossfade
import androidx.compose.animation.core.tween
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.NavigationBar
import androidx.compose.material3.NavigationBarItem
import androidx.compose.material3.NavigationBarItemDefaults
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Snackbar
import androidx.compose.material3.SnackbarHost
import androidx.compose.material3.SnackbarHostState
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LifecycleEventEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableLongStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.unisync.android.clipboard.LocalAttachment
import org.unisync.android.clipboard.saveAttachment
import org.unisync.android.nativebridge.EngineStatus
import org.unisync.android.nativebridge.PasteItem
import org.unisync.android.nativebridge.UniSyncBridge
import org.unisync.android.ui.components.E2eeStatusChip
import org.unisync.android.ui.components.UniSyncIconButton
import org.unisync.android.ui.components.UniSyncIcons
import org.unisync.android.ui.components.UniSyncMark
import org.unisync.android.ui.screens.CaptureScreen
import org.unisync.android.ui.screens.CircleScreen
import org.unisync.android.ui.screens.ClipboardScreen
import org.unisync.android.ui.screens.OnboardingScreen
import org.unisync.android.ui.screens.SendFilesScreen
import org.unisync.android.ui.screens.SettingsScreen
import org.unisync.android.ui.state.ClipActions
import org.unisync.android.ui.state.ClipFilter
import org.unisync.android.ui.state.FileAction
import org.unisync.android.ui.state.PendingDeletes
import org.unisync.android.ui.state.buildE2eeChip
import org.unisync.android.ui.theme.UniSyncPrefsState
import org.unisync.android.ui.theme.UniSyncSpacing
import org.unisync.android.ui.theme.UniSyncTheme

/** Bottom-navigation destinations (Clipboard · Send · Circle · Capture · Settings). */
enum class AppTab(val label: String) {
    CLIPBOARD("Clipboard"),
    SEND("Send"),
    CIRCLE("Circle"),
    CAPTURE("Capture"),
    SETTINGS("Settings");

    val icon: ImageVector
        get() = when (this) {
            CLIPBOARD -> UniSyncIcons.Clipboard
            SEND -> UniSyncIcons.Share
            CIRCLE -> UniSyncIcons.Circle
            CAPTURE -> UniSyncIcons.Capture
            SETTINGS -> UniSyncIcons.Settings
        }
}

/** Root composable: theme + onboarding gate + 4-tab scaffold. */
@Composable
fun UniSyncApp(prefs: UniSyncPrefsState) {
    UniSyncTheme(themeMode = prefs.themeMode, accent = prefs.accent) {
        var tabOrdinal by rememberSaveable { mutableStateOf(AppTab.CLIPBOARD.ordinal) }
        if (!prefs.onboardingDone) {
            OnboardingScreen(
                prefs = prefs,
                onStartLocal = {
                    tabOrdinal = AppTab.CLIPBOARD.ordinal
                    prefs.updateOnboardingDone(true)
                },
                onPairDevice = {
                    tabOrdinal = AppTab.CIRCLE.ordinal
                    prefs.updateOnboardingDone(true)
                }
            )
        } else {
            MainScaffold(
                prefs = prefs,
                tab = AppTab.entries[tabOrdinal.coerceIn(0, AppTab.entries.size - 1)],
                onTabChange = { tabOrdinal = it.ordinal }
            )
        }
    }
}

@Composable
private fun MainScaffold(prefs: UniSyncPrefsState, tab: AppTab, onTabChange: (AppTab) -> Unit) {
    val c = UniSyncTheme.colors
    val context = LocalContext.current
    val view = LocalView.current
    val scope = rememberCoroutineScope()
    val snackbar = remember { SnackbarHostState() }
    var toSave by rememberSaveable { mutableStateOf<String?>(null) }
    var showEncryption by rememberSaveable { mutableStateOf(false) }
    var fileChoices by remember { mutableStateOf<List<LocalAttachment>>(emptyList()) }
    var choiceAction by remember { mutableStateOf(FileAction.OPEN) }
    val savePicker = rememberLauncherForActivityResult(ActivityResultContracts.StartActivityForResult()) { result ->
        val path = toSave
        toSave = null
        if (result.resultCode == Activity.RESULT_OK && path != null) {
            result.data?.data?.let { target ->
                scope.launch {
                    val saved = context.saveAttachment(path, target)
                    snackbar.currentSnackbarData?.dismiss()
                    snackbar.showSnackbar(if (saved) "File saved" else "Couldn't save this file")
                }
            }
        }
    }
    fun chooseDestination(file: LocalAttachment) {
        toSave = file.file.path
        try {
            savePicker.launch(Intent(Intent.ACTION_CREATE_DOCUMENT).apply {
                addCategory(Intent.CATEGORY_OPENABLE)
                type = file.mimeType
                putExtra(Intent.EXTRA_TITLE, file.file.name)
            })
        } catch (e: Exception) {
            toSave = null
            throw e
        }
    }
    val actions = remember(context, view, scope, snackbar, prefs, savePicker) {
        ClipActions(context, scope, snackbar, prefs, view::hasWindowFocus) { files, action ->
            if (files.size == 1 && action == FileAction.SAVE) chooseDestination(files.first())
            else {
                fileChoices = files
                choiceAction = action
            }
        }
    }
    if (fileChoices.isNotEmpty()) {
        AlertDialog(
            onDismissRequest = { fileChoices = emptyList() },
            title = { Text(if (choiceAction == FileAction.SAVE) "Choose a file to save" else "Choose a file to open") },
            text = {
                LazyColumn(modifier = Modifier.heightIn(max = 360.dp)) {
                    items(fileChoices.size) { index ->
                        val file = fileChoices[index]
                        TextButton(onClick = {
                            fileChoices = emptyList()
                            actions.performFileAction(listOf(file), choiceAction)
                        }) { Text(file.file.name) }
                    }
                }
            },
            confirmButton = { TextButton(onClick = { fileChoices = emptyList() }) { Text("Cancel") } }
        )
    }

    val stateVersion by UniSyncBridge.stateVersion.collectAsState()
    val pending by PendingDeletes.pending.collectAsState()
    var query by rememberSaveable { mutableStateOf("") }
    var filterOrdinal by rememberSaveable { mutableStateOf(ClipFilter.ALL.ordinal) }
    val filter = ClipFilter.entries[filterOrdinal.coerceIn(0, ClipFilter.entries.size - 1)]
    var status by remember { mutableStateOf<EngineStatus?>(null) }
    var items by remember { mutableStateOf<List<PasteItem>>(emptyList()) }
    var syncing by remember { mutableStateOf(false) }
    var nowMs by remember { mutableLongStateOf(System.currentTimeMillis()) }

    status?.nearbyPairing?.takeIf { it.incoming }?.let { prompt ->
        var responding by remember(prompt.requestId) { mutableStateOf(false) }
        fun respond(approve: Boolean) {
            responding = true
            scope.launch {
                val result = withContext(Dispatchers.IO) {
                    runCatching { UniSyncBridge.respondToNearbyPairing(prompt.requestId, approve) }.getOrNull()
                }
                if (result?.optBoolean("ok") != true) {
                    responding = false
                    actions.message(result?.optString("error") ?: "Pairing request expired")
                }
            }
        }
        AlertDialog(
            onDismissRequest = { if (!responding) respond(false) },
            title = { Text("Pair with ${prompt.deviceName}?") },
            text = { Text("${prompt.platform} · Confirm the requesting device shows code ${prompt.code}.") },
            confirmButton = { TextButton(enabled = !responding, onClick = { respond(true) }) { Text("Approve") } },
            dismissButton = { TextButton(enabled = !responding, onClick = { respond(false) }) { Text("Deny") } }
        )
    }

    LifecycleEventEffect(Lifecycle.Event.ON_RESUME) {
        scope.launch {
            val fresh = withContext(Dispatchers.IO) {
                runCatching { UniSyncBridge.refreshConnectivity() }
                runCatching { UniSyncBridge.getStatus() }.getOrNull()
            }
            if (fresh != null) status = fresh
        }
    }

    LaunchedEffect(stateVersion, query) {
        if (query.isNotEmpty()) delay(120) // search debounce
        val loaded = withContext(Dispatchers.IO) {
            val s = runCatching { UniSyncBridge.getStatus() }.getOrNull()
            val list = runCatching { UniSyncBridge.searchItems(query, false, 200) }.getOrDefault(emptyList())
            s to list
        }
        status = loaded.first
        items = loaded.second
    }

    // Presence can go stale when an engine event is dropped. Re-read status on a short interval
    // without reloading the clipboard list.
    LaunchedEffect(Unit) {
        while (true) {
            delay(4_000)
            val fresh = withContext(Dispatchers.IO) {
                runCatching { UniSyncBridge.getStatus() }.getOrNull()
            }
            if (fresh != null) status = fresh
        }
    }

    // E2EE chip shows "syncing" for at least 1.2 s after engine activity.
    LaunchedEffect(stateVersion) {
        if (stateVersion > 0L) {
            syncing = true
            delay(1_200)
            syncing = false
        }
    }

    // Relative times tick every 30 s; every second while the undo countdown is visible.
    LaunchedEffect(pending.isNotEmpty()) {
        while (true) {
            delay(if (pending.isNotEmpty()) 1_000L else 30_000L)
            nowMs = System.currentTimeMillis()
        }
    }

    val chip = buildE2eeChip(status, syncing, prefs.relayUrl.isNotBlank())
    if (showEncryption && status?.nearbyPairing?.incoming != true && fileChoices.isEmpty()) {
        AlertDialog(
            onDismissRequest = { showEncryption = false },
            icon = { Icon(UniSyncIcons.E2eeOnline, contentDescription = null) },
            title = { Text("End-to-end encryption") },
            text = {
                Column(
                    modifier = Modifier.verticalScroll(rememberScrollState()),
                    verticalArrangement = Arrangement.spacedBy(12.dp)
                ) {
                    Text("UniSync encrypts clips and file transfers before they leave your device. Only devices in your Circle can read them.")
                    Text("If UniSync uses a relay, it carries encrypted data and can’t read your clips or files.")
                    Text(chip.description, style = MaterialTheme.typography.bodySmall)
                }
            },
            confirmButton = { TextButton(onClick = { showEncryption = false }) { Text("Done") } }
        )
    }
    val visibleItems = items.filter { it.id !in pending && filter.matches(it) }
    val secondsLeft = pending.values.maxOrNull()?.let { ((it - nowMs) / 1000L).toInt() } ?: 0

    Scaffold(
        containerColor = c.surface.canvas,
        topBar = {
            UniSyncTopBar(
                chip = chip,
                onChipClick = { showEncryption = true },
                onCaptureNow = actions::captureNow
            )
        },
        bottomBar = {
            Column {
                HorizontalDivider(color = c.border.subtle)
                NavigationBar(containerColor = c.surface.base, tonalElevation = 0.dp) {
                    AppTab.entries.forEach { item ->
                        NavigationBarItem(
                            selected = item == tab,
                            onClick = { onTabChange(item) },
                            icon = { Icon(item.icon, contentDescription = null) },
                            label = { Text(item.label, style = MaterialTheme.typography.labelMedium) },
                            colors = NavigationBarItemDefaults.colors(
                                selectedIconColor = c.accent.fg,
                                selectedTextColor = c.accent.fg,
                                indicatorColor = c.accent.subtle,
                                unselectedIconColor = c.text.secondary,
                                unselectedTextColor = c.text.secondary
                            )
                        )
                    }
                }
            }
        },
        snackbarHost = {
            SnackbarHost(snackbar) { data ->
                Snackbar(
                    snackbarData = data,
                    shape = RoundedCornerShape(12.dp),
                    containerColor = c.surface.floating,
                    contentColor = c.text.primary,
                    actionColor = c.accent.fg
                )
            }
        }
    ) { padding ->
        Crossfade(
            targetState = tab,
            animationSpec = tween(180),
            modifier = Modifier
                .fillMaxSize()
                .padding(padding),
            label = "tab"
        ) { current ->
            when (current) {
                AppTab.CLIPBOARD -> ClipboardScreen(
                    items = visibleItems,
                    status = status,
                    query = query,
                    onQueryChange = { query = it },
                    filter = filter,
                    onFilterChange = { filterOrdinal = it.ordinal },
                    pendingRemovalCount = pending.size,
                    pendingSecondsLeft = secondsLeft,
                    nowMs = nowMs,
                    actions = actions,
                    onUndoRemovals = PendingDeletes::undoAll
                )
                AppTab.SEND -> SendFilesScreen(status = status, actions = actions)
                AppTab.CIRCLE -> CircleScreen(status = status, actions = actions, active = tab == AppTab.CIRCLE)
                AppTab.CAPTURE -> CaptureScreen(prefs = prefs, actions = actions)
                AppTab.SETTINGS -> SettingsScreen(prefs = prefs, status = status, actions = actions)
            }
        }
    }
}

/** Top app bar (64 dp, `surface.canvas`): brand mark · UniSync · E2EE chip · Capture now. */
@Composable
private fun UniSyncTopBar(
    chip: org.unisync.android.ui.state.E2eeChipModel,
    onChipClick: () -> Unit,
    onCaptureNow: () -> Unit
) {
    val c = UniSyncTheme.colors
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .background(c.surface.canvas)
            .statusBarsPadding()
            .height(64.dp)
            .padding(start = UniSyncSpacing.screen, end = 4.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(8.dp)
    ) {
        UniSyncMark(size = 32.dp)
        Text(
            "UniSync",
            style = MaterialTheme.typography.titleLarge,
            color = c.text.primary,
            modifier = Modifier.weight(1f),
            maxLines = 1
        )
        E2eeStatusChip(model = chip, onClick = onChipClick)
        UniSyncIconButton(
            icon = UniSyncIcons.Capture,
            contentDescription = "Capture now",
            onClick = onCaptureNow,
            tint = c.accent.fg
        )
    }
}
