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
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import androidx.compose.ui.window.DialogProperties
import org.unisync.android.nativebridge.NearbyPairingPrompt
import org.unisync.android.ui.state.platformLabel
import org.unisync.android.ui.theme.UniSyncPin
import org.unisync.android.ui.theme.UniSyncTheme

@Composable
internal fun rememberVisiblePairingPrompt(
    prompt: NearbyPairingPrompt?,
    suspendForTeams: Boolean
): NearbyPairingPrompt? {
    var dismissedRequestId by rememberSaveable { mutableStateOf<String?>(null) }
    val incoming = prompt?.takeIf { it.incoming }
    LaunchedEffect(incoming?.requestId, suspendForTeams) {
        if (suspendForTeams && incoming != null) dismissedRequestId = incoming.requestId
    }
    return incoming?.takeUnless { suspendForTeams || it.requestId == dismissedRequestId }
}

/**
 * Another device asks to pair. Says what pairing does, and a stray tap outside answers nothing.
 * After approving, the dialog stays until the other device answers, so it can still be declined.
 */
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
                Text("${platformLabel(prompt.platform)} · " + when {
                    prompt.approved -> "You approved. Now confirm on ${prompt.deviceName}."
                    prompt.code.isBlank() -> "It used your PIN or QR code and wants to join."
                    else -> "Check that both screens show this code."
                })
                if (prompt.code.isNotBlank()) {
                    Text(
                        prompt.code,
                        Modifier.fillMaxWidth(),
                        style = UniSyncPin,
                        color = c.text.primary,
                        textAlign = TextAlign.Center
                    )
                }
                Text("Your clipboard history will sync with this device. Only pair a device you own.")
                TextButton(enabled = enabled, onClick = onUseTeams, modifier = Modifier.heightIn(min = 48.dp)) {
                    Text("Send to them in a team instead", color = c.accent.fg)
                }
            }
        },
        confirmButton = {
            TextButton(enabled = enabled && !prompt.approved, onClick = onPair) { Text("Pair", color = c.accent.fg) }
        },
        dismissButton = {
            TextButton(enabled = enabled, onClick = onDecline) { Text("Don’t pair", color = c.text.primary) }
        }
    )
}
