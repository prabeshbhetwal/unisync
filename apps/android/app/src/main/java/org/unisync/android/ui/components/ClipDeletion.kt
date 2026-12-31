package org.unisync.android.ui.components

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.selection.toggleable
import androidx.compose.material3.Checkbox
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.unit.dp
import org.unisync.android.nativebridge.PasteItem
import org.unisync.android.ui.theme.UniSyncPrefsState

/** Swipe, TalkBack, detail and selection actions share the same confirmation policy. */
internal class ClipDeletion(
    private val prefs: UniSyncPrefsState,
    private val isCurrent: () -> Boolean = { true },
    private val delete: (List<PasteItem>, confirmed: Boolean, onRemoved: () -> Unit) -> Unit
) {
    private var pending by mutableStateOf(emptySet<String>())
    val confirming get() = pending.isNotEmpty()

    fun request(clips: List<PasteItem>) {
        if (confirming || !isCurrent() || clips.isEmpty() || clips.any { it.codeCanBeBurned }) return
        if (clips.size == 1 && !clips.first().isPinned && !clips.first().isOtp && !prefs.confirmClipDelete) {
            delete(clips, false) {}
        } else {
            pending = clips.mapTo(mutableSetOf()) { it.id }
        }
    }

    fun dismiss() { pending = emptySet() }

    @Composable
    fun Confirmation(visible: List<PasteItem>, undoSeconds: Long) {
        if (!confirming) return
        val targets = visible.filter { it.id in pending && !it.codeCanBeBurned }
        // A change of Space, filter or remote deletion must never retarget an open dialog.
        if (targets.size != pending.size) {
            LaunchedEffect(pending) { dismiss() }
            return
        }
        val count = targets.size
        val pinned = targets.count { it.isPinned }
        val single = count == 1 && pinned == 0 && !targets.first().isOtp
        var skip by remember(pending, single) { mutableStateOf(false) }
        val where = if (prefs.localOnlyDeletes) "this device only" else "this device and your paired devices"
        ConfirmDialog(
            title = when {
                single -> "Delete clip?"
                count == 1 && pinned > 0 -> "Delete pinned clip?"
                count == 1 -> "Delete clip containing this code?"
                else -> "Delete $count clips?"
            },
            text = buildString {
                if (count > 1 && pinned > 0) append("Includes $pinned pinned ${if (pinned == 1) "clip" else "clips"}. ")
                append("Removes ${if (count == 1) "it" else "them"} from $where. You can undo for $undoSeconds seconds.")
            },
            confirmLabel = if (count == 1) "Delete" else "Delete $count",
            onConfirm = {
                // The previous dialog can still receive a click before the next composition.
                if (!isCurrent()) return@ConfirmDialog
                val rememberChoice = single && skip
                delete(targets, true) {
                    if (rememberChoice && isCurrent()) prefs.updateConfirmClipDelete(false)
                }
            },
            onDismiss = ::dismiss
        ) {
            if (single) Row(
                Modifier.fillMaxWidth().heightIn(min = 48.dp)
                    .toggleable(value = skip, role = Role.Checkbox, onValueChange = { skip = it }),
                horizontalArrangement = Arrangement.spacedBy(12.dp),
                verticalAlignment = Alignment.CenterVertically
            ) {
                Checkbox(checked = skip, onCheckedChange = null)
                Text("Don’t ask again for single clips")
            }
        }
    }
}
