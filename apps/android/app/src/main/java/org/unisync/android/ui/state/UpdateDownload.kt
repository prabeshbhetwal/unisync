package org.unisync.android.ui.state

import android.content.Context
import android.widget.Toast
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.unisync.android.nativebridge.UniSyncBridge
import java.io.File

/** An update download that carries on when Settings is left. Settings opens the installer. */
internal object UpdateDownload {
    data class Ready(val apk: File, val version: String)

    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
    var settingsVisible = false
    var running by mutableStateOf(false)
        private set
    var ready by mutableStateOf<Ready?>(null)
    var error by mutableStateOf<String?>(null)

    fun start(context: Context, version: String) {
        if (running) return
        val app = context.applicationContext
        running = true
        ready = null
        error = null
        scope.launch {
            val result = withContext(Dispatchers.IO) {
                val folder = File(app.cacheDir, "updates").apply { mkdirs() }
                runCatching { UniSyncBridge.downloadVerifiedUpdate(folder.absolutePath) }.getOrNull()
            }
            running = false
            val path = result?.takeIf { it.optBoolean("ok", false) }
                ?.let { UniSyncBridge.parseVerifiedUpdatePath(it) }
            if (path.isNullOrBlank()) {
                error = result?.optString("error")?.takeIf { it.isNotBlank() && it != "null" }
                    ?: "Update verification failed"
            } else {
                ready = Ready(File(path), version)
            }
            if (!settingsVisible) {
                val message = error ?: "UniSync $version is ready. Open Settings to install it."
                Toast.makeText(app, message, Toast.LENGTH_LONG).show()
                error = null
            }
        }
    }
}
