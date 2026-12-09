package org.unisync.android.ui

import android.content.Intent
import android.os.Bundle
import android.widget.Toast
import androidx.activity.ComponentActivity
import androidx.lifecycle.lifecycleScope
import kotlinx.coroutines.launch
import org.unisync.android.clipboard.ClipboardCapture
import org.unisync.android.service.UniSyncForegroundService

/** The tile uses an explicitly requested focused window to read Android's clipboard. */
class ClipboardGrabActivity : ComponentActivity() {

    private var handled = false

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        if (!UniSyncForegroundService.start(this)) {
            handled = true
            startActivity(Intent(this, MainActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_CLEAR_TOP))
            finish()
        }
    }

    override fun onWindowFocusChanged(hasFocus: Boolean) {
        super.onWindowFocusChanged(hasFocus)
        if (!hasFocus || handled) return
        handled = true
        lifecycleScope.launch {
            if (!hasWindowFocus()) {
                finish()
                return@launch
            }
            val initial = ClipboardCapture.read(this@ClipboardGrabActivity)
            val (clip, readResult) = ClipboardCapture.retryEmptyRead(this@ClipboardGrabActivity, initial, ::hasWindowFocus)
            val result = clip?.let { ClipboardCapture.capture(this@ClipboardGrabActivity, it, "Quick Tile") } ?: readResult
            Toast.makeText(applicationContext, result.message, Toast.LENGTH_SHORT).show()
            finish()
            @Suppress("DEPRECATION")
            overridePendingTransition(0, 0)
        }
    }
}
