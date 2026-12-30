package org.unisync.android.ui.components

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.CircleShape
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
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.role
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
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
            horizontalArrangement = Arrangement.spacedBy(6.dp)
        ) {
            items(options.take(visibleCount)) { option ->
                FilterChoice(label(option), option == selected) { onSelect(option) }
            }
            if (hidden.isNotEmpty()) item {
                var open by remember { mutableStateOf(false) }
                val active = hidden.firstOrNull { it == selected }
                Box {
                    FilterChoice(
                        active?.let { "More · ${label(it)}" } ?: "More",
                        active != null,
                        modifier = Modifier.semantics {
                            role = Role.Button
                            stateDescription = if (open) "Expanded" else "Collapsed"
                        },
                        trailing = if (open) UniSyncIcons.ExpandUp else UniSyncIcons.Expand
                    ) { open = true }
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
            if (pinned != null) item {
                FilterChoice("Pinned", pinned, leading = UniSyncIcons.Pin, onClick = onTogglePinned)
            }
        }
    }
}

@Composable
private fun FilterChoice(
    label: String,
    selected: Boolean,
    modifier: Modifier = Modifier,
    leading: ImageVector? = null,
    trailing: ImageVector? = null,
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
        trailingIcon = trailing?.let { icon -> { Icon(icon, null, Modifier.size(16.dp), tint = ink) } },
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
