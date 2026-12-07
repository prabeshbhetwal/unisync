package org.unisync.android.ui

import android.app.Activity
import android.content.Intent
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.provider.OpenableColumns
import android.widget.Toast
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import org.unisync.android.nativebridge.UniSyncBridge
import org.unisync.android.service.UniSyncForegroundService
import java.io.File

/**
 * Layer 1a: Android Share Sheet ingress (supports text, links, images, and ANY-SIZE files via streaming).
 * Uses constant-RAM buffered streaming instead of `readBytes()` so multi-GB videos never OOM.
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
        } else if (action == Intent.ACTION_SEND_MULTIPLE) {
            CoroutineScope(Dispatchers.IO).launch {
                val uris: ArrayList<Uri>? = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
                    intent.getParcelableArrayListExtra(Intent.EXTRA_STREAM, Uri::class.java)
                } else {
                    @Suppress("DEPRECATION")
                    intent.getParcelableArrayListExtra(Intent.EXTRA_STREAM)
                }
                uris?.forEach { uri -> handleSharedUri(uri, mime) }
                runOnUiThread {
                    Toast.makeText(
                        this@ShareActivity,
                        "Synced ${uris?.size ?: 0} file(s) via UniSync E2EE",
                        Toast.LENGTH_SHORT
                    ).show()
                    finish()
                }
            }
        } else {
            finish()
        }
    }

    private fun resolveDisplayName(uri: Uri): String {
        contentResolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME), null, null, null)?.use { c ->
            if (c.moveToFirst()) {
                val idx = c.getColumnIndex(OpenableColumns.DISPLAY_NAME)
                if (idx >= 0) {
                    val name = c.getString(idx)
                    if (!name.isNullOrBlank()) {
                        return name.replace('/', '_').replace('\\', '_')
                    }
                }
            }
        }
        return "shared-${System.currentTimeMillis()}.bin"
    }

    private fun handleSharedUri(uri: Uri, mime: String) {
        val fileName = resolveDisplayName(uri)
        val outDir = File(cacheDir, "shared-stream").apply { mkdirs() }
        val cacheFile = File(outDir, fileName)
        contentResolver.openInputStream(uri)?.use { input ->
            cacheFile.outputStream().use { output ->
                input.copyTo(output, bufferSize = 256 * 1024)
            }
        } ?: return

        if (mime.startsWith("image/") && cacheFile.length() <= 16L * 1024L * 1024L) {
            UniSyncBridge.captureImage(cacheFile.readBytes(), mime, "Android Share")
            cacheFile.delete()
        } else {
            UniSyncBridge.captureFile(cacheFile.absolutePath, "Android Share")
        }
    }
}
