package org.unisync.android.ui

import android.app.Activity
import android.content.ClipboardManager
import android.content.Context
import android.os.Bundle
import org.unisync.android.nativebridge.UniSyncBridge
import org.unisync.android.service.ShizukuClipboardBridge
import org.unisync.android.service.UniSyncForegroundService

/**
 * Invisible 1-frame activity that acquires window focus for ~30 ms so Android 10+
 * permits reading `ClipboardManager.primaryClip`, immediately syncs it over E2EE,
 * and finishes cleanly without disturbing the foreground app.
 */
class ClipboardGrabActivity : Activity() {

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        UniSyncForegroundService.start(this)
    }

    override fun onWindowFocusChanged(hasFocus: Boolean) {
        super.onWindowFocusChanged(hasFocus)
        if (!hasFocus) return
        val source = intent.getStringExtra(EXTRA_SOURCE_APP) ?: "Android"
        runCatching {
            val cm = getSystemService(Context.CLIPBOARD_SERVICE) as ClipboardManager
            val clip = cm.primaryClip
            if (clip != null && clip.itemCount > 0) {
                val sensitive = ShizukuClipboardBridge.isClipSensitive(clip.description)
                val item = clip.getItemAt(0)
                val text = item.coerceToText(this)?.toString()
                if (!text.isNullOrBlank()) {
                    UniSyncBridge.captureText(text, item.htmlText, source, sensitive)
                }
            }
        }
        finish()
        @Suppress("DEPRECATION")
        overridePendingTransition(0, 0)
    }

    companion object {
        const val EXTRA_SOURCE_APP = "extra_source_app"
    }
}
