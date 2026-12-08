package org.unisync.android.ui

import android.graphics.Color
import android.os.Bundle
import android.content.ClipboardManager
import androidx.activity.ComponentActivity
import androidx.activity.SystemBarStyle
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.activity.viewModels
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.lifecycle.lifecycleScope
import kotlinx.coroutines.launch
import org.unisync.android.clipboard.ClipboardCapture
import org.unisync.android.clipboard.clipboardManager
import org.unisync.android.service.UniSyncForegroundService
import org.unisync.android.ui.theme.UniSyncPrefs
import org.unisync.android.ui.theme.UniSyncTheme
import org.unisync.android.ui.theme.rememberUniSyncPrefsState
import org.unisync.android.ui.theme.resolveDarkTheme

/**
 * Single-activity Compose host. UI lives in `ui/UniSyncApp.kt` plus the `ui/screens`,
 * `ui/components` and `ui/state` packages; the theme in `ui/theme` (Encrypted Precision, DESIGN.md §10).
 */
class MainActivity : ComponentActivity() {
    private var profileReady by mutableStateOf(false)
    private val migration by viewModels<AndroidMigrationModel>()
    private var resumed = false
    private val clipboardListener = ClipboardManager.OnPrimaryClipChangedListener { captureWhileFocused() }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        startProfile()

        clipboardManager(this).addPrimaryClipChangedListener(clipboardListener)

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
            if (profileReady) {
                UniSyncApp(prefs)
            } else {
                UniSyncTheme(themeMode = prefs.themeMode, accent = prefs.accent) {
                    AndroidMigrationScreen(model = migration, onReady = ::startProfile)
                }
            }
        }
    }

    private fun startProfile() {
        profileReady = UniSyncForegroundService.start(this)
        captureWhileFocused()
    }

    override fun onResume() {
        super.onResume()
        resumed = true
        captureWhileFocused()
    }

    override fun onPause() {
        resumed = false
        super.onPause()
    }

    override fun onDestroy() {
        clipboardManager(this).removePrimaryClipChangedListener(clipboardListener)
        super.onDestroy()
    }

    override fun onWindowFocusChanged(hasFocus: Boolean) {
        super.onWindowFocusChanged(hasFocus)
        if (hasFocus) captureWhileFocused()
    }

    private fun captureWhileFocused() {
        if (!resumed || !hasWindowFocus() || !profileReady) return
        if (!UniSyncPrefs.getBoolean(this, UniSyncPrefs.KEY_AUTO_CAPTURE_ON_OPEN, true)) return
        val (clip, _) = ClipboardCapture.read(this)
        if (clip != null) lifecycleScope.launch { ClipboardCapture.capture(this@MainActivity, clip, "Android clipboard") }
    }
}
