package org.unisync.android.ui.screens

import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawingPadding
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.SnackbarHost
import androidx.compose.material3.SnackbarHostState
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.unit.dp
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import androidx.compose.ui.window.SecureFlagPolicy
import org.unisync.android.ui.components.asHeading
import org.unisync.android.ui.state.ClipActions
import org.unisync.android.ui.theme.rememberUniSyncPrefsState

/** Allows the sender to set up a team while their original draft remains available. */
@Composable
internal fun TeamSetupDialog(onBack: () -> Unit) {
    val context = LocalContext.current
    val prefs = rememberUniSyncPrefsState()
    val scope = rememberCoroutineScope()
    val snackbar = remember { SnackbarHostState() }
    val actions = remember(context, prefs, scope, snackbar) {
        ClipActions(context, scope, snackbar, prefs, hasWindowFocus = { true }, chooseFile = { _, _ -> })
    }
    Dialog(
        onDismissRequest = onBack,
        properties = DialogProperties(
            usePlatformDefaultWidth = false,
            decorFitsSystemWindows = false,
            securePolicy = SecureFlagPolicy.SecureOn
        )
    ) {
        Surface(Modifier.fillMaxSize()) {
            Column(Modifier.safeDrawingPadding().padding(horizontal = 12.dp, vertical = 8.dp)) {
                TextButton(onClick = onBack, modifier = Modifier.heightIn(min = 48.dp)) { Text("Back") }
                Text("Create or join a team", Modifier.asHeading(), style = MaterialTheme.typography.titleLarge)
                TeamsScreen(actions, Modifier.weight(1f))
                SnackbarHost(snackbar)
            }
        }
    }
}
