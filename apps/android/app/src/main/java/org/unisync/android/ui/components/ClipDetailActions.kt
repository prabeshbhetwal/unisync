package org.unisync.android.ui.components

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.RowScope
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import org.unisync.android.ui.theme.UniSyncTheme

/** Compact, labelled actions immediately below Copy. Labels can wrap at large font sizes. */
@Composable
internal fun RowScope.ClipTool(
    label: String,
    icon: ImageVector,
    enabled: Boolean = true,
    onClick: () -> Unit
) {
    val c = UniSyncTheme.colors
    val shape = RoundedCornerShape(16.dp)
    Column(
        Modifier.weight(1f).fillMaxHeight().heightIn(min = 64.dp)
            .clip(shape).background(c.surface.overlay).border(1.dp, c.border.subtle, shape)
            .clickable(enabled = enabled, role = Role.Button, onClick = onClick)
            .padding(horizontal = 4.dp, vertical = 10.dp),
        verticalArrangement = Arrangement.spacedBy(4.dp, Alignment.CenterVertically),
        horizontalAlignment = Alignment.CenterHorizontally
    ) {
        Icon(icon, null, Modifier.size(21.dp), tint = if (enabled) c.accent.fg else c.text.disabled)
        Text(
            label, style = MaterialTheme.typography.labelLarge, textAlign = TextAlign.Center,
            color = if (enabled) c.text.primary else c.text.disabled
        )
    }
}

@Composable
internal fun ClipActionGroup(content: @Composable ColumnScope.() -> Unit) {
    val c = UniSyncTheme.colors
    val shape = RoundedCornerShape(18.dp)
    Column(
        Modifier.fillMaxWidth().clip(shape).background(c.surface.raised).border(1.dp, c.border.subtle, shape),
        content = content
    )
}

/** Each action owns its whole row, including the icon, supporting text and disclosure. */
@Composable
internal fun ClipActionRow(
    label: String,
    icon: ImageVector,
    subtitle: String? = null,
    enabled: Boolean = true,
    trailing: ImageVector = UniSyncIcons.Next,
    onClick: () -> Unit
) {
    val c = UniSyncTheme.colors
    Row(
        Modifier.fillMaxWidth().heightIn(min = 52.dp)
            .clickable(enabled = enabled, role = Role.Button, onClick = onClick)
            .padding(horizontal = 16.dp, vertical = 12.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(12.dp)
    ) {
        Icon(icon, null, Modifier.size(20.dp), tint = if (enabled) c.accent.fg else c.text.disabled)
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
            Text(label, style = MaterialTheme.typography.titleSmall, color = if (enabled) c.text.primary else c.text.disabled)
            if (!subtitle.isNullOrBlank()) {
                Text(subtitle, style = MaterialTheme.typography.bodySmall, color = c.text.secondary)
            }
        }
        Icon(trailing, null, Modifier.size(18.dp), tint = if (enabled) c.text.tertiary else c.text.disabled)
    }
}
