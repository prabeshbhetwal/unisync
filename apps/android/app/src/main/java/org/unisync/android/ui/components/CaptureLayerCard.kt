package org.unisync.android.ui.components

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.FilledTonalButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.unit.dp
import org.unisync.android.ui.theme.UniSyncTheme

/**
 * One capture-layer card (DESIGN.md §10.4): 40 dp leading glyph, `titleSmall`, `bodySmall`
 * description, status pill top-right, `FilledTonalButton` action. The single recommended layer
 * is outlined with `accent.border`; disabled layers never nag.
 */
@Composable
fun CaptureLayerCard(
    icon: ImageVector,
    title: String,
    description: String,
    statusText: String,
    statusStyle: PillStyle,
    statusIcon: ImageVector?,
    actionLabel: String,
    onAction: () -> Unit,
    modifier: Modifier = Modifier,
    recommended: Boolean = false,
    extra: @Composable ColumnScope.() -> Unit = {}
) {
    val c = UniSyncTheme.colors
    UniSyncCard(
        modifier = modifier.fillMaxWidth(),
        borderColor = if (recommended) c.accent.border else c.border.subtle
    ) {
        Row(verticalAlignment = Alignment.Top, horizontalArrangement = Arrangement.spacedBy(12.dp)) {
            GlyphCircle(icon)
            Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                Text(title, style = MaterialTheme.typography.titleSmall, color = c.text.primary)
                Text(description, style = MaterialTheme.typography.bodySmall, color = c.text.secondary)
            }
            UniSyncPill(statusText, style = statusStyle, icon = statusIcon)
        }
        Column(Modifier.padding(start = 52.dp), content = extra)
        Spacer(Modifier.height(12.dp))
        FilledTonalButton(
            onClick = onAction,
            modifier = Modifier
                .padding(start = 52.dp)
                .heightIn(min = 48.dp),
            colors = if (recommended) {
                ButtonDefaults.filledTonalButtonColors(containerColor = c.accent.subtle, contentColor = c.accent.fg)
            } else {
                ButtonDefaults.filledTonalButtonColors(containerColor = c.surface.overlay, contentColor = c.text.primary)
            }
        ) {
            Text(actionLabel, style = MaterialTheme.typography.labelLarge)
        }
    }
}
