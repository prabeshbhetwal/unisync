package org.unisync.android.ui.components

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.sizeIn
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Switch
import androidx.compose.material3.SwitchDefaults
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import org.unisync.android.ui.theme.AccentName
import org.unisync.android.ui.theme.UniSyncCaption
import org.unisync.android.ui.theme.UniSyncPalettes
import org.unisync.android.ui.theme.UniSyncTheme

/** Settings group on `raised` with a `micro` title (DESIGN.md §9.8 IA, mobile). */
@Composable
fun SettingsGroup(
    title: String,
    icon: ImageVector,
    modifier: Modifier = Modifier,
    content: @Composable ColumnScope.() -> Unit
) {
    val c = UniSyncTheme.colors
    Column(modifier = modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(8.dp)) {
        Row(
            modifier = Modifier.padding(horizontal = 4.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(8.dp)
        ) {
            Icon(icon, contentDescription = null, tint = c.text.tertiary, modifier = Modifier.size(16.dp))
            SectionLabel(title)
        }
        UniSyncCard(
            modifier = Modifier.fillMaxWidth(),
            contentPadding = PaddingValues(horizontal = 16.dp, vertical = 8.dp),
            content = content
        )
    }
}

@Composable
fun SettingsDivider() {
    HorizontalDivider(color = UniSyncTheme.colors.border.subtle)
}

/** Title + helper text on the left, optional [trailing] control on the right. */
@Composable
fun SettingRow(
    title: String,
    modifier: Modifier = Modifier,
    subtitle: String? = null,
    onClick: (() -> Unit)? = null,
    trailing: (@Composable () -> Unit)? = null
) {
    val c = UniSyncTheme.colors
    val base = modifier
        .fillMaxWidth()
        .heightIn(min = 56.dp)
    val clickable = if (onClick != null) base.clickable(role = Role.Button, onClick = onClick) else base
    Row(
        modifier = clickable.padding(vertical = 8.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(12.dp)
    ) {
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
            Text(title, style = MaterialTheme.typography.bodyLarge, color = c.text.primary)
            if (subtitle != null) {
                Text(subtitle, style = MaterialTheme.typography.bodySmall, color = c.text.secondary)
            }
        }
        if (trailing != null) trailing()
    }
}

/** A setting whose whole row is one switch, for touch and for TalkBack. */
@Composable
fun SwitchRow(
    title: String,
    checked: Boolean,
    onCheckedChange: (Boolean) -> Unit,
    modifier: Modifier = Modifier,
    subtitle: String? = null,
    enabled: Boolean = true
) {
    SettingRow(
        title = title,
        modifier = modifier.toggleable(
            value = checked,
            enabled = enabled,
            role = Role.Switch,
            onValueChange = onCheckedChange
        ),
        subtitle = subtitle,
        trailing = { UniSyncSwitch(checked = checked, onCheckedChange = null, enabled = enabled) }
    )
}

/** M3 `Switch` colored from tokens: on = `accent.solid`. */
@Composable
fun UniSyncSwitch(
    checked: Boolean,
    onCheckedChange: ((Boolean) -> Unit)?,
    modifier: Modifier = Modifier,
    enabled: Boolean = true
) {
    val c = UniSyncTheme.colors
    Switch(
        checked = checked,
        onCheckedChange = onCheckedChange,
        modifier = modifier,
        enabled = enabled,
        colors = SwitchDefaults.colors(
            checkedThumbColor = c.accent.onSolid,
            checkedTrackColor = c.accent.solid,
            checkedBorderColor = c.accent.solid,
            uncheckedThumbColor = c.text.tertiary,
            uncheckedTrackColor = c.surface.overlay,
            uncheckedBorderColor = c.border.default,
            disabledCheckedThumbColor = c.accent.onSolid.copy(alpha = 0.7f),
            disabledCheckedTrackColor = c.accent.solid.copy(alpha = 0.45f),
            disabledCheckedBorderColor = c.accent.solid.copy(alpha = 0.45f),
            disabledUncheckedThumbColor = c.text.tertiary.copy(alpha = 0.45f),
            disabledUncheckedTrackColor = c.surface.overlay.copy(alpha = 0.6f),
            disabledUncheckedBorderColor = c.border.default.copy(alpha = 0.45f)
        )
    )
}

/**
 * Accent picker: 6 circular swatches (`solid` of the current mode) with a 2 dp ring and a check
 * on the selected one, caption label beneath. Every swatch guarantees >= 48x48 dp touch target
 * and wraps gracefully at 200% font scale.
 */
@OptIn(ExperimentalLayoutApi::class)
@Composable
fun AccentPicker(selected: AccentName, onSelect: (AccentName) -> Unit, modifier: Modifier = Modifier) {
    val c = UniSyncTheme.colors
    FlowRow(
        modifier = modifier
            .fillMaxWidth()
            .selectableGroup(),
        horizontalArrangement = Arrangement.SpaceEvenly,
        verticalArrangement = Arrangement.spacedBy(8.dp)
    ) {
        AccentName.entries.forEach { name ->
            val tokens = UniSyncPalettes.accent(name, c.isDark)
            val isSelected = name == selected
            Column(
                modifier = Modifier
                    .sizeIn(minWidth = 48.dp, minHeight = 48.dp)
                    .clip(RoundedCornerShape(12.dp))
                    .selectable(selected = isSelected, role = Role.RadioButton) { onSelect(name) }
                    .padding(horizontal = 4.dp, vertical = 4.dp)
                    .semantics { contentDescription = "${name.label} accent" + if (isSelected) ", selected" else "" },
                horizontalAlignment = Alignment.CenterHorizontally,
                verticalArrangement = Arrangement.spacedBy(4.dp)
            ) {
                Box(
                    modifier = Modifier
                        .size(48.dp)
                        .clip(CircleShape)
                        .border(
                            BorderStroke(2.dp, if (isSelected) tokens.ring else Color.Transparent),
                            CircleShape
                        )
                        .padding(6.dp)
                        .clip(CircleShape)
                        .background(tokens.solid),
                    contentAlignment = Alignment.Center
                ) {
                    if (isSelected) {
                        Icon(
                            UniSyncIcons.Check,
                            contentDescription = null,
                            tint = tokens.onSolid,
                            modifier = Modifier.size(18.dp)
                        )
                    }
                }
                Text(
                    text = name.label,
                    style = UniSyncCaption,
                    color = if (isSelected) c.text.primary else c.text.secondary
                )
            }
        }
    }
}
