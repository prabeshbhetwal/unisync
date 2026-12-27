package org.unisync.android.clipboard

import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.widget.Toast
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.unisync.android.nativebridge.UniSyncBridge

/** Handles Copy on [IncomingClipNotification]. */
class IncomingClipActionReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent?) {
        if (intent?.action != ACTION_COPY) return
        val itemId = intent.getStringExtra(EXTRA_ITEM_ID)?.takeIf { it.isNotBlank() } ?: return
        val appContext = context.applicationContext
        val pending = goAsync()
        scope.launch {
            try {
                val copied = runCatching {
                    val full = UniSyncBridge.itemText(itemId)?.takeIf { UniSyncBridge.visibleInWorkspace(itemId) }
                    val text = full?.text ?: return@runCatching false
                    withContext(Dispatchers.Main) { appContext.writeTextClip("UniSync", text, full.html) }
                    true
                }.getOrDefault(false)
                withContext(Dispatchers.Main) {
                    val message = if (copied) "Copied" else "Couldn't copy this clip. Open UniSync to try again."
                    Toast.makeText(appContext, message, Toast.LENGTH_SHORT).show()
                    if (copied) IncomingClipNotification.cancel(appContext)
                }
            } finally {
                pending?.finish()
            }
        }
    }

    companion object {
        const val ACTION_COPY = "org.unisync.android.action.COPY_INCOMING_CLIP"
        const val EXTRA_ITEM_ID = "org.unisync.android.extra.INCOMING_ITEM_ID"
        private val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
    }
}
