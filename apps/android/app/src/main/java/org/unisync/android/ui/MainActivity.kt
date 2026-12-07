package org.unisync.android.ui

import android.graphics.Color
import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.SystemBarStyle
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.compose.runtime.DisposableEffect
import org.unisync.android.service.UniSyncForegroundService
import org.unisync.android.ui.state.captureClipboardNow
import org.unisync.android.ui.theme.UniSyncPrefs
import org.unisync.android.ui.theme.rememberUniSyncPrefsState
import org.unisync.android.ui.theme.resolveDarkTheme

/**
 * Single-activity Compose host. UI lives in `ui/UniSyncApp.kt` plus the `ui/screens`,
 * `ui/components` and `ui/state` packages; the theme in `ui/theme` (Encrypted Precision, DESIGN.md §10).
 */
class MainActivity : ComponentActivity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        UniSyncForegroundService.start(this)

        setContent {
            val prefs = rememberUniSyncPrefsState()
            val dark = resolveDarkTheme(prefs.themeMode)
            // Edge-to-edge with transparent bars; icon contrast follows the in-app theme.
            DisposableEffect(dark) {
                enableEdgeToEdge(
                    statusBarStyle = SystemBarStyle.auto(Color.TRANSPARENT, Color.TRANSPARENT) { dark },
                    navigationBarStyle = SystemBarStyle.auto(Color.TRANSPARENT, Color.TRANSPARENT) { dark }
                )
                onDispose { }
            }
            UniSyncApp(prefs)
        }
    }

    override fun onWindowFocusChanged(hasFocus: Boolean) {
        super.onWindowFocusChanged(hasFocus)
        if (hasFocus && UniSyncPrefs.getBoolean(this, UniSyncPrefs.KEY_AUTO_CAPTURE_ON_OPEN, true)) {
            // Automatic foreground clipboard capture whenever user opens UniSync
            captureClipboardNow(this, "UniSync Android")
        }
    }
}
