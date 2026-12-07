package org.unisync.android.ui.components

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.FilterChip
import androidx.compose.material3.FilterChipDefaults
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import org.unisync.android.ui.theme.UniSyncTheme

/**
 * Horizontally scrolling single-select filter chips. The active chip is the only thing here
 * that uses the accent: `accent.subtle` fill, `accent.fg` label, `accent.border` outline.
 */
@Composable
fun <T> UniSyncFilterChips(
    options: List<T>,
    selected: T,
    label: (T) -> String,
    onSelect: (T) -> Unit,
    modifier: Modifier = Modifier
) {
    val c = UniSyncTheme.colors
    LazyRow(
        modifier = modifier,
        contentPadding = PaddingValues(horizontal = 16.dp),
        horizontalArrangement = Arrangement.spacedBy(8.dp)
    ) {
        items(options) { option ->
            val isSelected = option == selected
            FilterChip(
                selected = isSelected,
                onClick = { onSelect(option) },
                label = { Text(label(option), style = MaterialTheme.typography.labelLarge) },
                leadingIcon = if (isSelected) {
                    { Icon(UniSyncIcons.Check, contentDescription = null, modifier = Modifier.size(16.dp)) }
                } else {
                    null
                },
                shape = RoundedCornerShape(8.dp),
                colors = FilterChipDefaults.filterChipColors(
                    containerColor = c.surface.overlay,
                    labelColor = c.text.secondary,
                    iconColor = c.text.secondary,
                    selectedContainerColor = c.accent.subtle,
                    selectedLabelColor = c.accent.fg,
                    selectedLeadingIconColor = c.accent.fg
                ),
                border = FilterChipDefaults.filterChipBorder(
                    enabled = true,
                    selected = isSelected,
                    borderColor = c.border.default,
                    selectedBorderColor = c.accent.border
                )
            )
        }
    }
}
