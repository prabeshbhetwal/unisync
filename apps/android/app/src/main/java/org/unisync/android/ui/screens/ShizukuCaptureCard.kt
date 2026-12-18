package org.unisync.android.ui.screens

import android.content.Context
import android.content.Intent
import android.net.Uri
import android.widget.Toast
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import org.unisync.android.shizuku.ShizukuStatus
import org.unisync.android.ui.components.CaptureLayerCard
import org.unisync.android.ui.components.PillStyle
import org.unisync.android.ui.components.UniSyncIcons
import org.unisync.android.ui.theme.UniSyncTheme

private const val SHIZUKU_GUIDE_URL = "https://shizuku.rikka.app/guide/setup/"

private data class ShizukuUi(val pill: String, val style: PillStyle, val action: String, val body: String)

private fun openShizukuGuide(context: Context) {
    runCatching {
        context.startActivity(Intent(Intent.ACTION_VIEW, Uri.parse(SHIZUKU_GUIDE_URL)))
    }.onFailure {
        Toast.makeText(context, "Open $SHIZUKU_GUIDE_URL in a browser", Toast.LENGTH_LONG).show()
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
internal fun ShizukuCaptureCard(
    status: ShizukuStatus,
    onEnable: () -> Unit,
    onDisable: () -> Unit,
    onRequestPermission: () -> Unit,
    onRetry: () -> Unit
) {
    val c = UniSyncTheme.colors
    val context = LocalContext.current
    var showDisclosure by rememberSaveable(status) { mutableStateOf(false) }

    if (showDisclosure && status == ShizukuStatus.OFF) {
        ShizukuDisclosureDialog(
            onDismiss = { showDisclosure = false },
            onConfirmEnable = { showDisclosure = false; onEnable() },
            onOpenGuide = { openShizukuGuide(context) }
        )
    }

    val ui = when (status) {
        ShizukuStatus.OFF -> ShizukuUi("Off", PillStyle.NEUTRAL, "Set up Shizuku capture",
            "Sync text and supported images from other apps while keeping your usual keyboard. Requires Shizuku and ADB shell access.")
        ShizukuStatus.UNAVAILABLE -> ShizukuUi("Stopped", PillStyle.WARNING, "Check again",
            "Start Shizuku using wireless or USB debugging. Repeat after each reboot.")
        ShizukuStatus.NEEDS_PERMISSION -> ShizukuUi("Set up", PillStyle.WARNING, "Grant permission",
            "Allow UniSync in Shizuku to start capturing new copies.")
        ShizukuStatus.DENIED -> ShizukuUi("Denied", PillStyle.DANGER, "Check again",
            "Allow UniSync in Shizuku → Authorized applications, then tap Check again.")
        ShizukuStatus.CONNECTING -> ShizukuUi("Starting", PillStyle.INFO, "Disable",
            "Connecting to Shizuku…")
        ShizukuStatus.ACTIVE -> ShizukuUi("Active", PillStyle.SUCCESS, "Disable",
            "New text and supported images sync while unlocked. Restart Shizuku after a reboot.")
        ShizukuStatus.PAUSED -> ShizukuUi("Paused", PillStyle.WARNING, "Disable",
            "Turn on Automatic clipboard sync in Settings and start Background sync.")
        ShizukuStatus.ERROR -> ShizukuUi("Error", PillStyle.DANGER, "Retry",
            "Use Shizuku 13 or newer in ADB mode on the primary profile, then try again. Some phones restrict clipboard access.")
    }
    val statusIcon = when (ui.style) {
        PillStyle.SUCCESS -> UniSyncIcons.CheckCircle
        PillStyle.INFO -> UniSyncIcons.Syncing
        PillStyle.WARNING, PillStyle.DANGER -> UniSyncIcons.Warning
        else -> null
    }
    val onAction: () -> Unit = when (status) {
        ShizukuStatus.OFF -> ({ showDisclosure = true })
        ShizukuStatus.NEEDS_PERMISSION -> onRequestPermission
        ShizukuStatus.ACTIVE, ShizukuStatus.PAUSED, ShizukuStatus.CONNECTING -> onDisable
        else -> onRetry
    }
    val showGuide = status != ShizukuStatus.CONNECTING && status != ShizukuStatus.PAUSED
    val showSecondaryDisable = status != ShizukuStatus.OFF && status != ShizukuStatus.ACTIVE && showGuide

    CaptureLayerCard(
        icon = UniSyncIcons.Capture,
        title = "Shizuku capture",
        description = ui.body,
        statusText = ui.pill,
        statusStyle = ui.style,
        statusIcon = statusIcon,
        actionLabel = ui.action,
        onAction = onAction,
        modifier = Modifier.semantics { liveRegion = LiveRegionMode.Polite }
    ) {
        if (showGuide || showSecondaryDisable) {
            FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                if (showGuide) {
                    TextButton({ openShizukuGuide(context) }, Modifier.heightIn(min = 48.dp)) {
                        Text("Official guide", color = c.accent.fg)
                    }
                }
                if (showSecondaryDisable) {
                    TextButton(onDisable, Modifier.heightIn(min = 48.dp)) {
                        Text("Disable", color = c.status.danger.fg)
                    }
                }
            }
        }
    }
}

@Composable
private fun ShizukuDisclosureDialog(onDismiss: () -> Unit, onConfirmEnable: () -> Unit, onOpenGuide: () -> Unit) {
    val c = UniSyncTheme.colors
    AlertDialog(
        onDismissRequest = onDismiss,
        containerColor = c.surface.floating,
        titleContentColor = c.text.primary,
        textContentColor = c.text.secondary,
        shape = RoundedCornerShape(16.dp),
        title = { Text("Before enabling Shizuku") },
        text = {
            Column(Modifier.verticalScroll(rememberScrollState()), verticalArrangement = Arrangement.spacedBy(10.dp)) {
                Text("Shizuku gives UniSync broad ADB shell access, including access to your clipboard in the background. Continue only if you trust both apps.")
                Text("While unlocked, new text and supported images can sync to paired devices. UniSync skips copies marked sensitive. Some apps leave private information unmarked.")
                Text("Use the primary profile on Android 12 or later. Start Shizuku with wireless or USB debugging and restart it after a reboot. Root mode is unsupported.")
                Text("Disable capture here at any time. To revoke shell access, remove UniSync from Shizuku’s authorized apps.")
                TextButton(onOpenGuide, Modifier.heightIn(min = 48.dp)) { Text("Official Shizuku guide", color = c.accent.fg) }
            }
        },
        confirmButton = {
            TextButton(onConfirmEnable, Modifier.heightIn(min = 48.dp)) { Text("Enable capture", color = c.accent.fg) }
        },
        dismissButton = {
            TextButton(onDismiss, Modifier.heightIn(min = 48.dp)) { Text("Cancel", color = c.text.secondary) }
        }
    )
}
