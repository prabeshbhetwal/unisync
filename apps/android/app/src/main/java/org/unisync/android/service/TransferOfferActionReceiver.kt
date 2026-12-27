package org.unisync.android.service

import android.app.NotificationManager
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.widget.Toast
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.unisync.android.clipboard.receivedFilesDirectory
import org.unisync.android.nativebridge.UniSyncBridge

/** Handles Accept and Decline on an incoming file notification. */
class TransferOfferActionReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent?) {
        val transferId = intent?.getStringExtra(EXTRA_TRANSFER_ID)?.takeIf { it.isNotBlank() } ?: return
        val accept = when (intent.action) {
            ACTION_ACCEPT -> true
            ACTION_DECLINE -> false
            else -> return
        }
        val appContext = context.applicationContext
        val pending = goAsync()
        scope.launch {
            try {
                val done = runCatching {
                    if (accept) {
                        val folder = receivedFilesDirectory(appContext).apply { mkdirs() }.absolutePath
                        UniSyncBridge.acceptTransfer(transferId, folder)
                    } else {
                        UniSyncBridge.declineTransfer(transferId)
                    }.optBoolean("ok")
                }.getOrDefault(false)
                if (done) {
                    appContext.getSystemService(NotificationManager::class.java)?.cancel(TransferNotifications.OFFER_ID)
                } else {
                    withContext(Dispatchers.Main) {
                        val verb = if (accept) "accept" else "decline"
                        Toast.makeText(
                            appContext,
                            "Couldn't $verb this transfer. Open UniSync to try again.",
                            Toast.LENGTH_LONG
                        ).show()
                    }
                }
            } finally {
                pending?.finish()
            }
        }
    }

    companion object {
        const val ACTION_ACCEPT = "org.unisync.android.action.ACCEPT_TRANSFER"
        const val ACTION_DECLINE = "org.unisync.android.action.DECLINE_TRANSFER"
        const val EXTRA_TRANSFER_ID = "org.unisync.android.extra.TRANSFER_ID"
        private val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
    }
}
