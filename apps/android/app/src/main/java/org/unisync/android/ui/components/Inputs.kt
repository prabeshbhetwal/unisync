package org.unisync.android.ui.components

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextFieldDefaults
import androidx.compose.material3.Text
import androidx.compose.material3.TextFieldColors
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.unit.dp
import org.unisync.android.ui.theme.UniSyncTheme

/**
 * Outlined-field colors: `sunken` fill, `border.default` → `accent.solid` on focus.
 * Uses `text.secondary` for unfocused labels and placeholders on `surface.sunken` so light
 * mode comfortably exceeds WCAG 2.2 AA (>= 6.7:1) per DESIGN.md §14.1.
 */
@Composable
fun uniSyncFieldColors(): TextFieldColors {
    val c = UniSyncTheme.colors
    return OutlinedTextFieldDefaults.colors(
        focusedTextColor = c.text.primary,
        unfocusedTextColor = c.text.primary,
        focusedContainerColor = c.surface.sunken,
        unfocusedContainerColor = c.surface.sunken,
        cursorColor = c.accent.solid,
        focusedBorderColor = c.accent.solid,
        unfocusedBorderColor = c.border.default,
        focusedLabelColor = c.accent.fg,
        unfocusedLabelColor = c.text.secondary,
        focusedPlaceholderColor = c.text.secondary,
        unfocusedPlaceholderColor = c.text.secondary
    )
}

/** Docked search field — min height 48 dp (scales at 200% font size), `surface.sunken`. */
@Composable
fun UniSyncSearchField(
    value: String,
    onValueChange: (String) -> Unit,
    modifier: Modifier = Modifier,
    placeholder: String = "Search clipboard…"
) {
    val c = UniSyncTheme.colors
    val shape = RoundedCornerShape(12.dp)
    var focused by remember { mutableStateOf(false) }
    BasicTextField(
        value = value,
        onValueChange = onValueChange,
        singleLine = true,
        textStyle = MaterialTheme.typography.bodyLarge.copy(color = c.text.primary),
        cursorBrush = SolidColor(c.accent.solid),
        keyboardOptions = KeyboardOptions(imeAction = ImeAction.Search),
        modifier = modifier
            .fillMaxWidth()
            .heightIn(min = 48.dp)
            .clip(shape)
            .background(c.surface.sunken)
            .border(1.dp, if (focused) c.accent.solid else c.border.default, shape)
            .onFocusChanged { focused = it.isFocused },
        decorationBox = { inner ->
            Row(
                modifier = Modifier.padding(start = 12.dp, end = if (value.isEmpty()) 12.dp else 0.dp, top = 6.dp, bottom = 6.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp)
            ) {
                Icon(
                    UniSyncIcons.Search,
                    contentDescription = null,
                    tint = c.text.secondary,
                    modifier = Modifier.size(20.dp)
                )
                Box(modifier = Modifier.weight(1f), contentAlignment = Alignment.CenterStart) {
                    if (value.isEmpty()) {
                        Text(
                            text = placeholder,
                            style = MaterialTheme.typography.bodyLarge,
                            color = c.text.secondary,
                            maxLines = 1
                        )
                    }
                    inner()
                }
                if (value.isNotEmpty()) {
                    UniSyncIconButton(
                        icon = UniSyncIcons.Close,
                        contentDescription = "Clear search",
                        onClick = { onValueChange("") },
                        iconSize = 18.dp
                    )
                }
            }
        }
    )
}
