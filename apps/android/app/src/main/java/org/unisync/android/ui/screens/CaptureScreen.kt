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
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.Icon as MaterialIcon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.unit.dp
import androidx.core.content.ContextCompat
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LifecycleEventEffect
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import org.unisync.android.R
import org.unisync.android.service.UniSyncForegroundService
import org.unisync.android.service.UniSyncQuickTileService
import org.unisync.android.ui.components.CaptureLayerCard
import org.unisync.android.ui.components.PillStyle
import org.unisync.android.ui.components.UniSyncCard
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

private enum class Layer { SERVICE, IME }

private fun openSettings(context: Context, action: String) {
    val intent = Intent(action).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
    runCatching { context.startActivity(intent) }
}

private fun requestAddTile(context: Context, prefs: UniSyncPrefsState, actions: ClipActions) {
    if (Build.VERSION.SDK_INT >= 33) {
        val sbm = context.getSystemService(StatusBarManager::class.java)
        if (sbm == null) {
            actions.message("Quick Settings isn't available on this device")
            return
        }
        sbm.requestAddTileService(
            ComponentName(context, UniSyncQuickTileService::class.java),
            "Sync Clipboard",
            Icon.createWithResource(context, R.drawable.ic_stat_unisync),
            ContextCompat.getMainExecutor(context),
            java.util.function.Consumer<Int> { result ->
                val added = result == StatusBarManager.TILE_ADD_REQUEST_RESULT_TILE_ADDED ||
                    result == StatusBarManager.TILE_ADD_REQUEST_RESULT_TILE_ALREADY_ADDED
                if (added) prefs.updateTileRequested(true)
                actions.message(if (added) "Tile added to Quick Settings" else "Tile not added")
            }
        )
    } else {
        prefs.updateTileRequested(true)
        actions.message("Swipe down twice, tap Edit and drag “Sync Clipboard” into your tiles")
    }
}

/** Tab 3 — Clipboard capture hub for Android 10+ background clipboard limits (DESIGN.md §10.4). */
@Composable
fun CaptureScreen(
    prefs: UniSyncPrefsState,
    actions: ClipActions,
    modifier: Modifier = Modifier
) {
    val c = UniSyncTheme.colors
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    var tick by remember { mutableIntStateOf(0) }
    var showA11yDisclosure by remember { mutableStateOf(false) }
    LifecycleEventEffect(Lifecycle.Event.ON_RESUME) { tick++ }
    val layers: CaptureLayers = remember(tick, prefs.tileRequested) { readCaptureLayers(context, prefs.tileRequested) }
    val coverage = layers.coverage()

    val notificationPermission = rememberLauncherForActivityResult(ActivityResultContracts.RequestPermission()) {
        UniSyncForegroundService.start(context)
        scope.launch { delay(700); tick++ }
    }

    val recommended: Layer? = when {
        !layers.serviceRunning -> Layer.SERVICE
        coverage == CaptureCoverage.BASIC -> Layer.IME
        else -> null
    }

    LazyColumn(
        modifier = modifier.fillMaxSize(),
        contentPadding = PaddingValues(
            start = UniSyncSpacing.screen,
            end = UniSyncSpacing.screen,
            top = 8.dp,
            bottom = 32.dp
        ),
        verticalArrangement = Arrangement.spacedBy(UniSyncSpacing.cardGap)
    ) {
        item {
            val (style, icon) = when (coverage) {
                CaptureCoverage.KEYBOARD -> PillStyle.SUCCESS to UniSyncIcons.E2eeOnline
                CaptureCoverage.SHORTCUTS -> PillStyle.INFO to UniSyncIcons.CheckCircle
                CaptureCoverage.BASIC -> PillStyle.WARNING to UniSyncIcons.Warning
            }
            UniSyncCard(modifier = Modifier.fillMaxWidth()) {
                Row(verticalAlignment = Alignment.CenterVertically) {
                    Text(
                        "Capture coverage",
                        style = MaterialTheme.typography.titleMedium,
                        color = c.text.primary,
                        modifier = Modifier.weight(1f)
                    )
                    UniSyncPill(coverage.label, style = style, icon = icon)
                }
                Text(
                    coverage.explanation,
                    style = MaterialTheme.typography.bodySmall,
                    color = c.text.secondary,
                    modifier = Modifier.padding(top = 4.dp, bottom = 12.dp)
                )
                Button(
                    onClick = actions::captureNow,
                    modifier = Modifier
                        .fillMaxWidth()
                        .height(48.dp),
                    shape = CircleShape,
                    colors = ButtonDefaults.buttonColors(containerColor = c.accent.solid, contentColor = c.accent.onSolid)
                ) {
                    MaterialIcon(UniSyncIcons.Capture, null, modifier = Modifier.size(18.dp))
                    Spacer(Modifier.size(8.dp))
                    Text("Grab current clipboard now")
                }
            }
        }

        item {
            CaptureLayerCard(
                icon = UniSyncIcons.Notifications,
                title = "Foreground service",
                description = "Keeps sync running. Incoming text goes to your clipboard. Open the Clipboard tab to use incoming files and images.",
                statusText = if (layers.serviceRunning) "Active" else "Stopped",
                statusStyle = if (layers.serviceRunning) PillStyle.SUCCESS else PillStyle.WARNING,
                statusIcon = if (layers.serviceRunning) UniSyncIcons.CheckCircle else UniSyncIcons.Warning,
                actionLabel = if (layers.serviceRunning) "Stop" else "Start",
                recommended = recommended == Layer.SERVICE,
                onAction = {
                    if (layers.serviceRunning) {
                        context.stopService(Intent(context, UniSyncForegroundService::class.java))
                        scope.launch { delay(500); tick++ }
                    } else if (Build.VERSION.SDK_INT >= 33 &&
                        ContextCompat.checkSelfPermission(context, Manifest.permission.POST_NOTIFICATIONS) !=
                        PackageManager.PERMISSION_GRANTED
                    ) {
                        notificationPermission.launch(Manifest.permission.POST_NOTIFICATIONS)
                    } else {
                        UniSyncForegroundService.start(context)
                        scope.launch { delay(700); tick++ }
                    }
                }
            )
        }

        item {
            CaptureLayerCard(
                icon = UniSyncIcons.Capture,
                title = "Quick Settings tile",
                description = "Tap “Sync Clipboard” to open a focused capture window for the current clipboard.",
                statusText = if (layers.tileAdded) "Added" else "Not added",
                statusStyle = if (layers.tileAdded) PillStyle.SUCCESS else PillStyle.NEUTRAL,
                statusIcon = if (layers.tileAdded) UniSyncIcons.CheckCircle else null,
                actionLabel = "Add tile",
                onAction = { requestAddTile(context, prefs, actions) }
            )
        }

        item {
            val ime = layers
            CaptureLayerCard(
                icon = UniSyncIcons.Keyboard,
                title = "UniSync Clipboard Keyboard",
                description = "When selected as your keyboard, it can read the clipboard. Pasting attachments requires a compatible app.",
                statusText = when {
                    !ime.imeEnabled -> "Not enabled"
                    !ime.imeDefault -> "Enabled · not default"
                    else -> "Enabled"
                },
                statusStyle = if (ime.imeEnabled) PillStyle.SUCCESS else PillStyle.NEUTRAL,
                statusIcon = if (ime.imeEnabled) UniSyncIcons.CheckCircle else null,
                actionLabel = if (ime.imeEnabled && !ime.imeDefault) "Switch keyboard" else "Open keyboard settings",
                recommended = recommended == Layer.IME,
                onAction = {
                    if (ime.imeEnabled && !ime.imeDefault) {
                        val imm = context.getSystemService(Context.INPUT_METHOD_SERVICE) as InputMethodManager
                        imm.showInputMethodPicker()
                    } else {
                        openSettings(context, Settings.ACTION_INPUT_METHOD_SETTINGS)
                    }
                }
            )
        }

        item {
            CaptureLayerCard(
                icon = UniSyncIcons.Accessibility,
                title = "Accessibility capture",
                description = "Detects some Copy actions and opens a brief capture window. Use Share → UniSync if an app’s Copy action goes undetected.",
                statusText = if (layers.accessibilityOn) "On" else "Off",
                statusStyle = if (layers.accessibilityOn) PillStyle.SUCCESS else PillStyle.NEUTRAL,
                statusIcon = if (layers.accessibilityOn) UniSyncIcons.CheckCircle else null,
                actionLabel = "Open accessibility settings",
                onAction = { showA11yDisclosure = true }
            )
        }

    }

    if (showA11yDisclosure) {
        AlertDialog(
            onDismissRequest = { showA11yDisclosure = false },
            containerColor = c.surface.floating,
            titleContentColor = c.text.primary,
            textContentColor = c.text.secondary,
            title = { Text("Accessibility access") },
            text = {
                Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    Text("UniSync checks supported click and notification labels for Copy actions and opens a window to read the clipboard.")
                    Text("UniSync skips clips marked sensitive. You can turn Accessibility capture off in Android Settings.")
                }
            },
            confirmButton = {
                TextButton(onClick = {
                    showA11yDisclosure = false
                    openSettings(context, Settings.ACTION_ACCESSIBILITY_SETTINGS)
                }) { Text("Continue", color = c.accent.fg) }
            },
            dismissButton = { TextButton(onClick = { showA11yDisclosure = false }) { Text("Not now") } }
        )
    }
}
