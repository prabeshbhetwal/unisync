package org.unisync.android.ui

import android.app.Activity
import android.content.Intent
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.widget.Toast
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import org.unisync.android.nativebridge.UniSyncBridge
import org.unisync.android.service.UniSyncForegroundService
import java.io.File

/**
 * Layer 1a: Android Share Sheet ingress.
 * Share any text, URL, screenshot, or file to UniSync from any Android app to E2EE-sync
 * it immediately to your paired Mac, Windows, and Linux devices.
 */
class ShareActivity : Activity() {

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        UniSyncForegroundService.start(this)

        val action = intent?.action
        val mime = intent?.type ?: "text/plain"

        if (action == Intent.ACTION_SEND) {
            CoroutineScope(Dispatchers.IO).launch {
                val sharedText = intent.getStringExtra(Intent.EXTRA_TEXT)
                if (!sharedText.isNullOrBlank()) {
                    UniSyncBridge.captureText(sharedText, null, "Android Share", false)
                } else {
                    val uri: Uri? = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
                        intent.getParcelableExtra(Intent.EXTRA_STREAM, Uri::class.java)
                    } else {
                        @Suppress("DEPRECATION")
                        intent.getParcelableExtra(Intent.EXTRA_STREAM)
                    }
                    if (uri != null) {
                        handleSharedUri(uri, mime)
                    }
                }
                runOnUiThread {
                    Toast.makeText(this@ShareActivity, "Synced via UniSync E2EE", Toast.LENGTH_SHORT).show()
                    finish()
                }
            }
        } else {
            finish()
        }
    }

    private fun handleSharedUri(uri: Uri, mime: String) {
        val bytes = contentResolver.openInputStream(uri)?.use { it.readBytes() } ?: return
        if (mime.startsWith("image/")) {
            UniSyncBridge.captureImage(bytes, mime, "Android Share")
        } else {
            val cacheFile = File(cacheDir, "shared-${System.currentTimeMillis()}.bin")
            cacheFile.writeBytes(bytes)
            UniSyncBridge.captureFile(cacheFile.absolutePath, "Android Share")
        }
    }
}
