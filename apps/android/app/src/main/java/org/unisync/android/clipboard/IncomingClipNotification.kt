package org.unisync.android.clipboard

import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.widget.Toast
import androidx.core.app.NotificationCompat
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.unisync.android.R
import org.unisync.android.nativebridge.PasteItem
import org.unisync.android.nativebridge.UniSyncBridge
import org.unisync.android.ui.MainActivity

/** Quiet "a clip arrived" alert, used when new copies are not put on this phone's clipboard. */
internal object IncomingClipNotification {
    const val CHANNEL_ID = "unisync_incoming_clips"
    const val NOTIFICATION_ID = 14138

    fun post(context: Context, item: PasteItem) {
        val manager = context.getSystemService(NotificationManager::class.java) ?: return
        manager.createNotificationChannel(
            NotificationChannel(CHANNEL_ID, "New clips from your devices", NotificationManager.IMPORTANCE_LOW).apply {
                description = "Shown when new copies are not put on this phone's clipboard"
                setShowBadge(false)
            }
        )
        val flags = PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT
        val copy = PendingIntent.getBroadcast(
            context,
            NOTIFICATION_ID,
            Intent(context, IncomingClipActionReceiver::class.java)
                .setAction(IncomingClipActionReceiver.ACTION_COPY)
                .putExtra(IncomingClipActionReceiver.EXTRA_ITEM_ID, item.id),
            flags
        )
        val open = PendingIntent.getActivity(
            context,
            NOTIFICATION_ID,
            Intent(context, MainActivity::class.java)
                .addFlags(Intent.FLAG_ACTIVITY_SINGLE_TOP or Intent.FLAG_ACTIVITY_CLEAR_TOP),
            flags
        )
        // The clip's content stays out of the notification shade and the lock screen.
        val notification = NotificationCompat.Builder(context, CHANNEL_ID)
            .setSmallIcon(R.drawable.ic_stat_unisync)
            .setContentTitle("From ${item.originDeviceName} · text")
            .setPriority(NotificationCompat.PRIORITY_LOW)
            .setVisibility(NotificationCompat.VISIBILITY_PRIVATE)
            .setOnlyAlertOnce(true)
            .setAutoCancel(true)
            .setContentIntent(open)
            .addAction(NotificationCompat.Action.Builder(0, "Copy", copy).setAuthenticationRequired(true).build())
            .build()
        runCatching { manager.notify(NOTIFICATION_ID, notification) }
    }

    fun cancel(context: Context) {
        context.getSystemService(NotificationManager::class.java)?.cancel(NOTIFICATION_ID)
    }
}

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
