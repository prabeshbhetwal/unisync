package org.unisync.android.ui

import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import org.unisync.android.service.UniSyncForegroundService
import org.unisync.android.ui.theme.UniSyncTheme

/** What to tell the user when sync isn't running, or null while it is running or starting. */
internal fun syncOffMessage(state: UniSyncForegroundService.EngineState, stoppedByUser: Boolean, startError: String?): String? = when {
    state == UniSyncForegroundService.EngineState.STOPPED && stoppedByUser -> "Sync is off"
    state == UniSyncForegroundService.EngineState.FAILED -> startError ?: "Sync couldn't start"
    else -> null
}

@Composable
internal fun SyncOffBar(onStartFailed: () -> Unit) {
    val context = LocalContext.current
    val state by UniSyncForegroundService.engineState.collectAsStateWithLifecycle()
    val message = syncOffMessage(
        state,
        UniSyncForegroundService.isStoppedByUser(context),
        UniSyncForegroundService.startError
    ) ?: return
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .padding(horizontal = 12.dp)
            .semantics { liveRegion = LiveRegionMode.Polite },
        verticalAlignment = Alignment.CenterVertically
    ) {
        Text(message, Modifier.weight(1f), color = UniSyncTheme.colors.text.primary)
        TextButton(onClick = { if (!UniSyncForegroundService.start(context)) onStartFailed() }) {
            Text(if (state == UniSyncForegroundService.EngineState.FAILED) "Retry" else "Start")
        }
    }
}
