package org.unisync.android.ui.components

import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.ui.unit.dp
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
    destructive: Boolean = true
) {
    val c = UniSyncTheme.colors
    AlertDialog(
        onDismissRequest = onDismiss,
        containerColor = c.surface.floating,
        titleContentColor = c.text.primary,
        textContentColor = c.text.secondary,
        shape = RoundedCornerShape(16.dp),
        title = { Text(title) },
        text = { Text(text) },
        confirmButton = {
            TextButton(onClick = { onDismiss(); onConfirm() }) {
                Text(confirmLabel, color = if (destructive) c.status.danger.fg else c.accent.fg)
            }
        },
        dismissButton = { TextButton(onClick = onDismiss) { Text(dismissLabel, color = c.text.primary) } }
    )
}
