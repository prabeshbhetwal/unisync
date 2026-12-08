package org.unisync.android.ui

import android.app.Activity
import android.content.Intent
import android.os.Bundle
import android.widget.Toast
import org.unisync.android.service.UniSyncForegroundService
import org.unisync.android.ui.state.captureClipboardNow

/**
 * Invisible 1-frame activity that acquires window focus for ~30 ms so Android 10+
 * permits reading `ClipboardManager.primaryClip`, immediately syncs it over E2EE,
 * and finishes cleanly without disturbing the foreground app. A short toast confirms
 * the capture (Quick Tile / Accessibility triggers otherwise give no feedback).
 */
class ClipboardGrabActivity : Activity() {

    private var handled = false

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        if (!UniSyncForegroundService.start(this)) {
            handled = true
            if (intent.getStringExtra(EXTRA_SOURCE_APP) == "Quick Tile") {
                startActivity(Intent(this, MainActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_CLEAR_TOP))
            }
            finish()
        }
    }

    override fun onWindowFocusChanged(hasFocus: Boolean) {
        super.onWindowFocusChanged(hasFocus)
        if (!hasFocus || handled) return
        handled = true
        val source = intent.getStringExtra(EXTRA_SOURCE_APP) ?: "Android"
        val captured = captureClipboardNow(this, source)
        // Only the explicit Quick Tile tap shows a toast; passive Accessibility triggers stay silent.
        if (source == "Quick Tile") {
            Toast.makeText(
                applicationContext,
                if (captured) "Synced to your Circle · E2EE" else "Clipboard is empty",
                Toast.LENGTH_SHORT
            ).show()
        }
        finish()
        @Suppress("DEPRECATION")
        overridePendingTransition(0, 0)
    }

    companion object {
        const val EXTRA_SOURCE_APP = "extra_source_app"
    }
}
