package org.unisync.android.ui.components

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.heightIn
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import androidx.lifecycle.ViewModel
import androidx.lifecycle.viewModelScope
import kotlinx.coroutines.launch
import org.unisync.android.ui.theme.UniSyncTheme

/**
 * The clip being edited. Kept in memory across rotation and background updates. Clip text can be
 * private or large, so it is never written to saved instance state.
 */
internal class ClipEditDraft : ViewModel() {
    private var itemId by mutableStateOf<String?>(null)
    private var base by mutableStateOf("")
    var text by mutableStateOf("")
    var saving by mutableStateOf(false)
        private set

    /** Writes the draft and closes it only once [write] reports success, so a failed save loses nothing. */
    fun save(write: suspend (String) -> Boolean) {
        val id = itemId ?: return
        if (saving) return
        saving = true
        viewModelScope.launch {
            try {
                if (write(text) && itemId == id) stop()
            } finally {
                saving = false
            }
        }
    }

    fun isEditing(id: String) = itemId == id

    fun start(id: String, current: String) {
        itemId = id
        base = current
        text = current
    }

    fun stop() {
        itemId = null
        base = ""
        text = ""
    }

    /** True when the clip's text is no longer the text this edit started from. */
    fun conflictsWith(current: String) = itemId != null && current != base && current != text

    fun keepMine(current: String) {
        base = current
    }
}

@Composable
internal fun ClipEditConflict(onKeepMine: () -> Unit, onUseTheirs: () -> Unit) {
    val c = UniSyncTheme.colors
    Column {
        Text(
            "This clip changed while you were editing.",
            style = MaterialTheme.typography.bodySmall,
            color = c.status.warning.fg
        )
        Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            TextButton(onClick = onKeepMine, modifier = Modifier.heightIn(min = 48.dp)) { Text("Keep mine") }
            TextButton(onClick = onUseTheirs, modifier = Modifier.heightIn(min = 48.dp)) { Text("Use theirs") }
        }
    }
}
