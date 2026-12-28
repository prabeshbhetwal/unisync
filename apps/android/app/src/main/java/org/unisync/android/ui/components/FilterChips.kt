package org.unisync.android.ui.components

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.FilterChip
import androidx.compose.material3.FilterChipDefaults
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalDensity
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
    modifier: Modifier = Modifier,
    overflow: Boolean = false,
    pinned: Boolean? = null,
    onTogglePinned: () -> Unit = {}
) {
    BoxWithConstraints(modifier) {
        val fontScale = LocalDensity.current.fontScale
        val visibleCount = when {
            !overflow || maxWidth >= (720 * fontScale).dp -> options.size
            maxWidth >= (340 * fontScale).dp -> 3
            else -> 2
        }
        val hidden = options.drop(visibleCount)
        LazyRow(
            contentPadding = PaddingValues(horizontal = 16.dp),
            horizontalArrangement = Arrangement.spacedBy(8.dp)
        ) {
            items(options.take(visibleCount)) { option ->
                FilterChoice(label(option), option == selected) { onSelect(option) }
            }
            if (hidden.isNotEmpty()) item {
                var open by remember { mutableStateOf(false) }
                val active = hidden.firstOrNull { it == selected }
                Box {
                    FilterChoice(active?.let { "More · ${label(it)}" } ?: "More", active != null) { open = true }
                    DropdownMenu(expanded = open, onDismissRequest = { open = false }) {
                        hidden.forEach { option ->
                            DropdownMenuItem(
                                text = { Text(label(option)) },
                                trailingIcon = if (option == selected) {
                                    { Icon(UniSyncIcons.Check, "Selected") }
                                } else null,
                                onClick = {
                                    onSelect(option)
                                    open = false
                                }
                            )
                        }
                    }
                }
            }
            if (pinned != null) item { FilterChoice("Pinned", pinned, onTogglePinned) }
        }
    }
}

@Composable
private fun FilterChoice(label: String, selected: Boolean, onClick: () -> Unit) {
    val c = UniSyncTheme.colors
    FilterChip(
        selected = selected,
        onClick = onClick,
        modifier = Modifier.heightIn(min = 48.dp),
        label = { Text(label, style = MaterialTheme.typography.labelLarge) },
        shape = RoundedCornerShape(8.dp),
        colors = FilterChipDefaults.filterChipColors(
            containerColor = c.surface.overlay,
            labelColor = c.text.secondary,
            selectedContainerColor = c.accent.subtle,
            selectedLabelColor = c.accent.fg
        ),
        border = FilterChipDefaults.filterChipBorder(
            enabled = true,
            selected = selected,
            borderColor = c.border.default,
            selectedBorderColor = c.accent.border
        )
    )
}
