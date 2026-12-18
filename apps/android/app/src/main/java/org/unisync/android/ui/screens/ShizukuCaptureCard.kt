package org.unisync.android.ui.screens

import android.content.Intent
import android.net.Uri
import android.widget.Toast
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import org.unisync.android.shizuku.ShizukuStatus
import org.unisync.android.ui.components.CaptureLayerCard
import org.unisync.android.ui.components.PillStyle
import org.unisync.android.ui.components.UniSyncIcons

@Composable
internal fun ShizukuCaptureCard(
    status: ShizukuStatus,
    onEnable: () -> Unit,
    onDisable: () -> Unit,
    onRequestPermission: () -> Unit,
    onRetry: () -> Unit
) {
    val context = LocalContext.current
    var confirm by remember(status) { mutableStateOf(false) }
    val (label, description) = when (status) {
        ShizukuStatus.OFF -> "Off" to "Sync new text and supported images from other apps while keeping your usual keyboard. Requires Shizuku and ADB shell access."
        ShizukuStatus.PAUSED -> "Paused" to "Turn on Automatic clipboard sync in Settings and start Background sync."
        ShizukuStatus.CONNECTING -> "Starting" to "Connecting to Shizuku…"
        ShizukuStatus.ACTIVE -> "Active" to "New text and supported images sync in the background. Restart Shizuku after a reboot."
        ShizukuStatus.NEEDS_PERMISSION -> "Set up" to "Allow UniSync in Shizuku to start capturing copies."
        ShizukuStatus.DENIED -> "Denied" to "Allow UniSync in Shizuku’s Authorized applications, then check again."
        ShizukuStatus.UNAVAILABLE -> "Stopped" to "Start Shizuku using wireless debugging or USB debugging. Repeat after each reboot."
        ShizukuStatus.ERROR -> "Error" to "Use Shizuku 13 or newer in ADB mode on the primary profile, then try again. Some phones restrict clipboard access."
    }
    val off = status == ShizukuStatus.OFF
    CaptureLayerCard(
        icon = UniSyncIcons.Capture,
        title = "Shizuku capture",
        description = description,
        statusText = label,
        statusStyle = when (status) {
            ShizukuStatus.ACTIVE -> PillStyle.SUCCESS
            ShizukuStatus.ERROR, ShizukuStatus.DENIED, ShizukuStatus.UNAVAILABLE -> PillStyle.WARNING
            else -> PillStyle.NEUTRAL
        },
        statusIcon = if (status == ShizukuStatus.ACTIVE) UniSyncIcons.CheckCircle else null,
        actionLabel = if (off) "Set up Shizuku capture" else "Disable Shizuku capture",
        onAction = if (off) ({ confirm = true }) else onDisable,
        modifier = Modifier.semantics { liveRegion = LiveRegionMode.Polite }
    ) {
        when (status) {
            ShizukuStatus.NEEDS_PERMISSION -> TextButton(onClick = onRequestPermission) { Text("Allow access") }
            ShizukuStatus.ERROR, ShizukuStatus.DENIED, ShizukuStatus.UNAVAILABLE ->
                TextButton(onClick = onRetry) { Text("Check again") }
            else -> Unit
        }
        if (off || status == ShizukuStatus.ERROR || status == ShizukuStatus.UNAVAILABLE) {
            TextButton(onClick = {
                val guide = Uri.parse("https://shizuku.rikka.app/guide/setup/")
                runCatching { context.startActivity(Intent(Intent.ACTION_VIEW, guide)) }.onFailure {
                    Toast.makeText(context, "Open $guide in a browser", Toast.LENGTH_LONG).show()
                }
            }) { Text("Shizuku setup guide") }
        }
    }
    if (confirm) {
        AlertDialog(
            onDismissRequest = { confirm = false },
            title = { Text("Enable Shizuku capture?") },
            text = {
                Text(
                    "Shizuku gives UniSync broad ADB shell access, including the ability to read your clipboard in the background. Only continue if you trust both apps.\n\n" +
                        "While unlocked, new text and supported images can sync to paired devices. UniSync skips copies marked sensitive. Some apps leave private information unmarked.\n\n" +
                        "Use the primary profile on Android 12 or later. Start Shizuku in ADB mode with wireless or USB debugging and restart it after each reboot. Root mode is unsupported.",
                    modifier = Modifier.verticalScroll(rememberScrollState())
                )
            },
            confirmButton = {
                TextButton(onClick = {
                    confirm = false
                    onEnable()
                }) { Text("Enable capture") }
            },
            dismissButton = { TextButton(onClick = { confirm = false }) { Text("Cancel") } }
        )
    }
}
