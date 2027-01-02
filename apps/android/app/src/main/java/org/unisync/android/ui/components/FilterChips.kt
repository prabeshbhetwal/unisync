package org.unisync.android.ui.components

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material3.FilterChip
import androidx.compose.material3.FilterChipDefaults
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import org.unisync.android.ui.theme.UniSyncTheme

/**
 * A single content filter and an independent, optional pinned-only toggle.
 */
@Composable
fun <T> UniSyncFilterChips(
    options: List<T>,
    selected: T,
    label: (T) -> String,
    onSelect: (T) -> Unit,
    modifier: Modifier = Modifier,
    pinned: Boolean? = null,
    onTogglePinned: () -> Unit = {}
) {
    LazyRow(
        modifier = modifier,
        contentPadding = PaddingValues(horizontal = 16.dp),
        horizontalArrangement = Arrangement.spacedBy(6.dp)
    ) {
        items(options) { option ->
            FilterChoice(label(option), option == selected) { onSelect(option) }
        }
        if (pinned != null) item {
            FilterChoice("Pinned", pinned, leading = UniSyncIcons.Pin, onClick = onTogglePinned)
        }
    }
}

@Composable
private fun FilterChoice(
    label: String,
    selected: Boolean,
    modifier: Modifier = Modifier,
    leading: ImageVector? = null,
    onClick: () -> Unit
) {
    val c = UniSyncTheme.colors
    val ink = if (selected) c.accent.onSolid else c.text.secondary
    FilterChip(
        modifier = modifier,
        selected = selected,
        onClick = onClick,
        // Material reserves a 48 dp touch target around the smaller visible pill.
        label = {
            Text(
                label, Modifier.padding(vertical = 7.dp),
                style = MaterialTheme.typography.labelLarge,
                fontWeight = if (selected) FontWeight.SemiBold else FontWeight.Medium,
                maxLines = 1
            )
        },
        leadingIcon = leading?.let { icon -> { Icon(icon, null, Modifier.size(16.dp), tint = ink) } },
        shape = CircleShape,
        colors = FilterChipDefaults.filterChipColors(
            containerColor = c.surface.overlay,
            labelColor = c.text.secondary,
            selectedContainerColor = c.accent.solid,
            selectedLabelColor = c.accent.onSolid
        ),
        border = FilterChipDefaults.filterChipBorder(
            enabled = true,
            selected = selected,
            borderColor = c.border.subtle,
            selectedBorderColor = c.accent.solid
        )
    )
}
