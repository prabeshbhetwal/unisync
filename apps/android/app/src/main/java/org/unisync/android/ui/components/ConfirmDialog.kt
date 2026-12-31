package org.unisync.android.ui.components

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import androidx.compose.ui.window.DialogProperties
import org.unisync.android.ui.theme.UniSyncTheme

/** Asks once before an action that can't be taken back. */
@Composable
internal fun ConfirmDialog(
    title: String,
    text: String,
    confirmLabel: String,
    onConfirm: () -> Unit,
    onDismiss: () -> Unit,
    dismissLabel: String = "Cancel",
    destructive: Boolean = true,
    enabled: Boolean = true,
    properties: DialogProperties = DialogProperties(),
    extraContent: (@Composable () -> Unit)? = null
) {
    val c = UniSyncTheme.colors
    AlertDialog(
        onDismissRequest = onDismiss,
        properties = properties,
        containerColor = c.surface.floating,
        titleContentColor = c.text.primary,
        textContentColor = c.text.secondary,
        shape = RoundedCornerShape(16.dp),
        title = { Text(title) },
        text = {
            Column(Modifier.verticalScroll(rememberScrollState()), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                Text(text)
                extraContent?.invoke()
            }
        },
        confirmButton = {
            val confirm = { onDismiss(); onConfirm() }
            if (destructive) {
                Button(
                    onClick = confirm,
                    enabled = enabled,
                    modifier = Modifier.heightIn(min = 48.dp),
                    colors = ButtonDefaults.buttonColors(c.status.danger.solid, c.status.danger.onSolid)
                ) { Text(confirmLabel) }
            } else {
                TextButton(onClick = confirm, enabled = enabled, modifier = Modifier.heightIn(min = 48.dp)) { Text(confirmLabel, color = c.accent.fg) }
            }
        },
        dismissButton = {
            TextButton(onClick = onDismiss, modifier = Modifier.heightIn(min = 48.dp)) {
                Text(dismissLabel, color = c.accent.fg)
            }
        }
    )
}
