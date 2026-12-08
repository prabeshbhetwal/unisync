package org.unisync.android.ui

import android.content.Intent
import android.os.Bundle
import android.widget.Toast
import androidx.activity.ComponentActivity
import androidx.lifecycle.lifecycleScope
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import org.unisync.android.clipboard.CaptureResult
import org.unisync.android.clipboard.ClipboardCapture
import org.unisync.android.service.UniSyncForegroundService

/**
 * The tile and supported Accessibility triggers use a focused window to read Android's clipboard.
 */
class ClipboardGrabActivity : ComponentActivity() {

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
        lifecycleScope.launch {
            if (source != "Quick Tile") delay(120)
            var (clip, readResult) = ClipboardCapture.read(this@ClipboardGrabActivity)
            if (readResult == CaptureResult.EMPTY && clip == null && hasWindowFocus()) {
                delay(120)
                val retry = ClipboardCapture.read(this@ClipboardGrabActivity)
                clip = retry.first
                readResult = retry.second
            }
            val result = clip?.let { ClipboardCapture.capture(this@ClipboardGrabActivity, it, source) } ?: readResult
            if (source == "Quick Tile") {
                Toast.makeText(applicationContext, result.message, Toast.LENGTH_SHORT).show()
            }
            finish()
            @Suppress("DEPRECATION")
            overridePendingTransition(0, 0)
        }
    }

    companion object {
        const val EXTRA_SOURCE_APP = "extra_source_app"
    }
}
