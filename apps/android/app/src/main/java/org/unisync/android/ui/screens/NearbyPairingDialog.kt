package org.unisync.android.ui.screens

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import androidx.compose.ui.window.DialogProperties
import org.unisync.android.nativebridge.NearbyPairingPrompt
import org.unisync.android.ui.state.platformLabel
import org.unisync.android.ui.theme.UniSyncPin
import org.unisync.android.ui.theme.UniSyncTheme

/** Another device asks to pair. Says what pairing does, and a stray tap outside answers nothing. */
@Composable
internal fun NearbyPairingDialog(
    prompt: NearbyPairingPrompt,
    enabled: Boolean,
    onPair: () -> Unit,
    onDecline: () -> Unit,
    onUseTeams: () -> Unit
) {
    val c = UniSyncTheme.colors
    AlertDialog(
        onDismissRequest = { if (enabled) onDecline() },
        properties = DialogProperties(dismissOnClickOutside = false),
        containerColor = c.surface.floating,
        titleContentColor = c.text.primary,
        textContentColor = c.text.secondary,
        shape = RoundedCornerShape(16.dp),
        title = { Text("Pair with ${prompt.deviceName}?") },
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                Text("${platformLabel(prompt.platform)} · Check that both screens show this code.")
                Text(
                    prompt.code,
                    Modifier.fillMaxWidth(),
                    style = UniSyncPin,
                    color = c.text.primary,
                    textAlign = TextAlign.Center
                )
                Text("Your clipboard history will sync with this device. Only pair a device you own.")
                TextButton(enabled = enabled, onClick = onUseTeams, modifier = Modifier.heightIn(min = 48.dp)) {
                    Text("Share with someone else instead", color = c.accent.fg)
                }
            }
        },
        confirmButton = {
            TextButton(enabled = enabled, onClick = onPair) { Text("Pair", color = c.accent.fg) }
        },
        dismissButton = {
            TextButton(enabled = enabled, onClick = onDecline) { Text("Don’t pair", color = c.text.primary) }
        }
    )
}
