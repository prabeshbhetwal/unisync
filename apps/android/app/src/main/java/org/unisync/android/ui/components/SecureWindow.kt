package org.unisync.android.ui.components

import android.view.Window
import android.view.WindowManager
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.ui.platform.LocalContext
import java.util.WeakHashMap

private val holders = WeakHashMap<Window, Int>()

/** Keeps screenshots and the Recents preview blank while private content is on screen. */
@Composable
internal fun SecureWindow() {
    val window = LocalContext.current.findActivity()?.window ?: return
    DisposableEffect(window) {
        val flag = WindowManager.LayoutParams.FLAG_SECURE
        val count = holders[window] ?: 0
        // Another screen may already protect this window. Only undo what was added here.
        val protects = count > 0 || (window.attributes.flags and flag) == 0
        if (protects) {
            holders[window] = count + 1
            window.addFlags(flag)
        }
        onDispose {
            if (protects) {
                val left = (holders[window] ?: 1) - 1
                if (left > 0) {
                    holders[window] = left
                } else {
                    holders.remove(window)
                    window.clearFlags(flag)
                }
            }
        }
    }
}
