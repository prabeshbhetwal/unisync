package org.unisync.android.ui.screens

import android.Manifest
import android.app.StatusBarManager
import android.content.ComponentName
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.graphics.drawable.Icon
import android.os.Build
import android.provider.Settings
import android.view.inputmethod.InputMethodManager
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.Icon as MaterialIcon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalWindowInfo
import androidx.compose.ui.unit.dp
import androidx.core.content.ContextCompat
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LifecycleEventEffect
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import org.unisync.android.R
import org.unisync.android.service.UniSyncForegroundService
import org.unisync.android.service.UniSyncQuickTileService
import org.unisync.android.shizuku.ShizukuStatus
import org.unisync.android.shizuku.shizukuSupported
import org.unisync.android.ui.components.LocalDockInset
import org.unisync.android.ui.components.CaptureLayerCard
import org.unisync.android.ui.components.PillStyle
import org.unisync.android.ui.components.UniSyncCard
import org.unisync.android.ui.components.SettingsGroup
import org.unisync.android.ui.components.UniSyncIcons
import org.unisync.android.ui.components.UniSyncPill
import org.unisync.android.ui.state.CaptureCoverage
import org.unisync.android.ui.state.CaptureLayers
import org.unisync.android.ui.state.ClipActions
import org.unisync.android.ui.state.coverage
import org.unisync.android.ui.state.readCaptureLayers
import org.unisync.android.ui.theme.UniSyncPrefsState
import org.unisync.android.ui.theme.UniSyncSpacing
import org.unisync.android.ui.theme.UniSyncTheme

private fun openSettings(context: Context, action: String) {
    val intent = Intent(action).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
    runCatching { context.startActivity(intent) }
}

internal fun requestAddTile(context: Context, actions: ClipActions) {
    if (Build.VERSION.SDK_INT >= 33) {
        val sbm = context.getSystemService(StatusBarManager::class.java)
        if (sbm == null) {
            actions.message("Quick Settings isn't available on this device")
            return
        }
        sbm.requestAddTileService(
            ComponentName(context, UniSyncQuickTileService::class.java),
            "Sync clipboard",
            Icon.createWithResource(context, R.drawable.ic_stat_unisync),
            ContextCompat.getMainExecutor(context),
            java.util.function.Consumer<Int> { result ->
                val added = result == StatusBarManager.TILE_ADD_REQUEST_RESULT_TILE_ADDED ||
                    result == StatusBarManager.TILE_ADD_REQUEST_RESULT_TILE_ALREADY_ADDED
                if (added) {
                    actions.prefs.updateTileRequested(true)
                    actions.confirmFeedback()
                }
                actions.message(if (added) "Tile added to Quick Settings" else "Tile not added")
            }
        )
    } else {
        actions.message("Swipe down twice, tap Edit and drag “Sync clipboard” into your tiles")
    }
}

/** Tab 4 — Clipboard capture hub for Android 10+ background clipboard limits (DESIGN.md §10.4). */
@Composable
fun CaptureScreen(
    prefs: UniSyncPrefsState,
    actions: ClipActions,
    modifier: Modifier = Modifier,
    listState: LazyListState = rememberLazyListState()
) {
    val c = UniSyncTheme.colors
    val context = LocalContext.current
    var tick by remember { mutableIntStateOf(0) }
    LifecycleEventEffect(Lifecycle.Event.ON_RESUME) {
        tick++
        if (prefs.shizukuCapture) UniSyncForegroundService.checkShizuku()
    }
    val layers: CaptureLayers = remember(tick, prefs.tileRequested, LocalWindowInfo.current.isWindowFocused) {
        readCaptureLayers(context)
    }
    val coverage = layers.coverage()
    val engineState by UniSyncForegroundService.engineState.collectAsStateWithLifecycle()
    val serviceRunning = engineState == UniSyncForegroundService.EngineState.READY
    val serviceStarting = engineState == UniSyncForegroundService.EngineState.STARTING
    val stopped = engineState == UniSyncForegroundService.EngineState.STOPPED && UniSyncForegroundService.isStoppedByUser(context)
    val bridge by UniSyncForegroundService.shizukuStatus.collectAsStateWithLifecycle()
    val shizuku = when {
        !prefs.shizukuCapture -> ShizukuStatus.OFF
        !serviceRunning || !prefs.automaticClipboardSync -> ShizukuStatus.PAUSED
        bridge == ShizukuStatus.OFF -> ShizukuStatus.CONNECTING
        else -> bridge
    }
    val enhanced = shizuku == ShizukuStatus.ACTIVE

    val notificationPermission = rememberLauncherForActivityResult(ActivityResultContracts.RequestPermission()) {
        if (!UniSyncForegroundService.start(context)) actions.message("Couldn't start background sync")
    }

    LazyColumn(
        state = listState,
        modifier = modifier.fillMaxSize(),
        contentPadding = PaddingValues(
            start = UniSyncSpacing.screen,
            end = UniSyncSpacing.screen,
            top = 8.dp,
            bottom = LocalDockInset.current + 20.dp
        ),
        verticalArrangement = Arrangement.spacedBy(UniSyncSpacing.cardGap)
    ) {
        item {
            val (style, icon) = if (stopped || !prefs.automaticClipboardSync) {
                PillStyle.NEUTRAL to null
            } else if (enhanced) {
                PillStyle.SUCCESS to UniSyncIcons.E2eeOnline
            } else when (coverage) {
                CaptureCoverage.KEYBOARD -> if (layers.imeDefault && serviceRunning) {
                    PillStyle.SUCCESS to UniSyncIcons.E2eeOnline
                } else PillStyle.INFO to UniSyncIcons.Keyboard
                CaptureCoverage.SHORTCUTS -> PillStyle.INFO to UniSyncIcons.CheckCircle
                CaptureCoverage.BASIC -> PillStyle.INFO to UniSyncIcons.CheckCircle
            }
            val coverageLabel = when {
                stopped -> "Sync is off"
                enhanced -> "Shizuku active"
                prefs.automaticClipboardSync -> coverage.label
                else -> "Automatic sync off"
            }
            val coverageExplanation = when {
                stopped -> "Nothing is captured while sync is off. Start Background sync below to capture clips again."
                !prefs.automaticClipboardSync ->
                    "Automatic capture and automatic Paste are off. Use Share → UniSync, the Quick Settings tile, or Sync clipboard."
                Build.VERSION.SDK_INT < Build.VERSION_CODES.Q -> coverage.explanation
                enhanced -> "New text and supported images sync while your phone is unlocked. Keep using your usual keyboard."
                layers.imeDefault && !serviceRunning ->
                    "Start Background sync to capture copies while the UniSync keyboard is selected. You can also use Share → UniSync in Gallery."
                layers.imeDefault ->
                    "With the UniSync keyboard selected and background sync running, UniSync can capture copies in other apps. If a photo is missing, use Share → UniSync in Gallery."
                else ->
                    "Use Share → UniSync or tap Sync clipboard after copying. For background capture, select the UniSync keyboard or enable Shizuku on supported devices."
            }
            UniSyncCard(modifier = Modifier.fillMaxWidth()) {
                Row(verticalAlignment = Alignment.CenterVertically) {
                    Text(
                        "What works now",
                        style = MaterialTheme.typography.titleMedium,
                        color = c.text.primary,
                        modifier = Modifier.weight(1f)
                    )
                    UniSyncPill(coverageLabel, style = style, icon = icon)
                }
                Text(
                    coverageExplanation,
                    style = MaterialTheme.typography.bodySmall,
                    color = c.text.secondary,
                    modifier = Modifier.padding(top = 4.dp, bottom = 12.dp)
                )
                Button(
                    onClick = actions::captureNow,
                    modifier = Modifier
                        .fillMaxWidth()
                        .heightIn(min = 48.dp),
                    shape = CircleShape,
                    colors = ButtonDefaults.buttonColors(containerColor = c.accent.solid, contentColor = c.accent.onSolid)
                ) {
                    MaterialIcon(UniSyncIcons.Capture, null, modifier = Modifier.size(18.dp))
                    Spacer(Modifier.size(8.dp))
                    Text("Sync clipboard")
                }
            }
        }

        item {
            CaptureLayerCard(
                icon = UniSyncIcons.Capture,
                title = "Quick Settings tile",
                description = "Recommended for this phone. Tap “Sync clipboard” after copying to capture a clip and return to your app.",
                statusText = if (layers.tileAdded) "Manual · ready" else "Manual · not added",
                statusStyle = if (layers.tileAdded) PillStyle.SUCCESS else PillStyle.NEUTRAL,
                statusIcon = if (layers.tileAdded) UniSyncIcons.CheckCircle else null,
                actionLabel = "Add tile",
                onAction = { requestAddTile(context, actions) }
            )
        }

        item {
            CaptureLayerCard(
                icon = UniSyncIcons.Notifications,
                title = "Background sync",
                description = "Keeps your history syncing when you minimise UniSync or dismiss it from Recents. " +
                    "Android may pause sync in the background. After a Force stop in Android Settings, open UniSync to resume.",
                statusText = when (engineState) {
                    UniSyncForegroundService.EngineState.READY -> "Active"
                    UniSyncForegroundService.EngineState.STARTING -> "Starting…"
                    UniSyncForegroundService.EngineState.FAILED -> "Couldn't start"
                    UniSyncForegroundService.EngineState.STOPPED -> "Stopped"
                },
                statusStyle = if (serviceRunning) PillStyle.SUCCESS else PillStyle.NEUTRAL,
                statusIcon = if (serviceRunning) UniSyncIcons.CheckCircle else null,
                actionLabel = if (serviceRunning || serviceStarting) "Stop" else "Start",
                onAction = {
                    if (serviceRunning || serviceStarting) {
                        UniSyncForegroundService.stop(context)
                    } else if (Build.VERSION.SDK_INT >= 33 &&
                        ContextCompat.checkSelfPermission(context, Manifest.permission.POST_NOTIFICATIONS) !=
                        PackageManager.PERMISSION_GRANTED
                    ) {
                        notificationPermission.launch(Manifest.permission.POST_NOTIFICATIONS)
                    } else if (!UniSyncForegroundService.start(context)) {
                        actions.message("Couldn't start background sync")
                    }
                }
            )
        }

        if (!shizukuSupported(context) && !prefs.shizukuCapture) {
            item {
                SettingsGroup("Optional background capture", UniSyncIcons.Capture) {
                    Text("Shizuku capture is unavailable on this phone.", style = MaterialTheme.typography.bodyMedium)
                }
            }
        } else {
            item {
                ShizukuCaptureCard(
                    status = shizuku,
                    onEnable = { prefs.updateShizukuCapture(true) },
                    onDisable = { prefs.updateShizukuCapture(false) },
                    onRequestPermission = { UniSyncForegroundService.checkShizuku(requestPermission = true) },
                    onRetry = { UniSyncForegroundService.checkShizuku() }
                )
            }
        }


        item {
            val ime = layers
            CaptureLayerCard(
                icon = UniSyncIcons.Keyboard,
                title = "UniSync Clipboard Keyboard",
                description = "A fast secondary clipboard-switcher panel (no letter keys). Keep your usual typing keyboard, switch to UniSync from the keyboard globe to paste history or grab a clip, then tap the keyboard switch to return.",
                statusText = when {
                    !ime.imeEnabled -> "Off"
                    ime.imeDefault -> "On"
                    else -> "Ready in switcher"
                },
                statusStyle = if (ime.imeEnabled) PillStyle.SUCCESS else PillStyle.NEUTRAL,
                statusIcon = if (ime.imeEnabled) UniSyncIcons.CheckCircle else null,
                actionLabel = if (ime.imeEnabled) "Switch keyboard" else "Enable in keyboard settings",
                onAction = {
                    if (ime.imeEnabled) {
                        val imm = context.getSystemService(Context.INPUT_METHOD_SERVICE) as InputMethodManager
                        imm.showInputMethodPicker()
                    } else {
                        openSettings(context, Settings.ACTION_INPUT_METHOD_SETTINGS)
                    }
                }
            )
        }
    }
}
