package org.unisync.android.service

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import android.content.Intent
import android.net.wifi.WifiManager
import android.os.Build
import android.os.Environment
import android.os.IBinder
import java.io.File
import androidx.core.app.NotificationCompat
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.launch
import org.unisync.android.R
import org.unisync.android.nativebridge.PasteItem
import org.unisync.android.nativebridge.UniSyncBridge
import org.unisync.android.ui.MainActivity

/**
 * Persistent foreground service keeping the Rust E2EE UniSync engine alive on Android.
 *
 * Incoming sync (Mac / Windows / Linux -> Android) is 100% automatic and silent:
 * every incoming remote clipboard item is immediately written to Android's system
 * `ClipboardManager` so the user can paste right away in any app.
 */
class UniSyncForegroundService : Service() {

    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
    private var multicastLock: WifiManager.MulticastLock? = null

    override fun onCreate() {
        super.onCreate()
        ensureNotificationChannel()
        startForeground(NOTIFICATION_ID, buildStatusNotification("E2EE Universal Clipboard active"))

        // Acquire Wi-Fi multicast lock so Rust mDNS LAN discovery sees Mac & Windows peers
        runCatching {
            val wifi = applicationContext.getSystemService(Context.WIFI_SERVICE) as WifiManager
            multicastLock = wifi.createMulticastLock("UniSyncMdnsLock").apply {
                setReferenceCounted(true)
                acquire()
            }
        }

        val dataDir = profileDirectory(this).absolutePath
        val deviceName = "${Build.MANUFACTURER} ${Build.MODEL}".trim()

        scope.launch {
            UniSyncBridge.start(dataDir, deviceName, 14129)
            val dlDir = File(
                Environment.getExternalStoragePublicDirectory(Environment.DIRECTORY_DOWNLOADS),
                "UniSync"
            ).apply { runCatching { mkdirs() } }
            UniSyncBridge.configureTransfers(true, dlDir.absolutePath)
            // Start opt-in Shizuku silent background listener if user enabled & granted Shizuku
            ShizukuClipboardBridge.startIfPermitted(applicationContext)
        }

        scope.launch(Dispatchers.Main) {
            UniSyncBridge.remotePastes.collect { item ->
                applyRemotePasteToAndroidClipboard(item)
            }
        }
        scope.launch {
            val notifications = getSystemService(NotificationManager::class.java)
            UniSyncBridge.stateVersion.map {
                runCatching { UniSyncBridge.getStatus()?.nearbyPairing?.takeIf { it.incoming } }.getOrNull()
            }.distinctUntilChanged().collect { prompt ->
                if (prompt == null) {
                    notifications.cancel(PAIRING_NOTIFICATION_ID)
                } else {
                    val openApp = PendingIntent.getActivity(
                        this@UniSyncForegroundService, PAIRING_NOTIFICATION_ID,
                        Intent(this@UniSyncForegroundService, MainActivity::class.java),
                        PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT
                    )
                    val notification = NotificationCompat.Builder(this@UniSyncForegroundService, PAIRING_CHANNEL_ID)
                        .setSmallIcon(R.drawable.ic_stat_unisync)
                        .setContentTitle("UniSync pairing request")
                        .setContentText("${prompt.deviceName} wants to pair. Open UniSync to respond.")
                        .setContentIntent(openApp)
                        .setVisibility(NotificationCompat.VISIBILITY_PRIVATE)
                        .setAutoCancel(true)
                        .build()
                    runCatching { notifications.notify(PAIRING_NOTIFICATION_ID, notification) }
                }
            }
        }
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        return START_STICKY
    }

    override fun onDestroy() {
        ShizukuClipboardBridge.stop()
        scope.cancel()
        runCatching {
            if (multicastLock?.isHeld == true) multicastLock?.release()
        }
        UniSyncBridge.stop()
        getSystemService(NotificationManager::class.java).cancel(PAIRING_NOTIFICATION_ID)
        super.onDestroy()
    }

    override fun onBind(intent: Intent?): IBinder? = null

    private fun applyRemotePasteToAndroidClipboard(item: PasteItem) {
        if (item.previewText.isEmpty()) return
        val cm = getSystemService(Context.CLIPBOARD_SERVICE) as ClipboardManager
        // Stamp echo-prevention guard before writing
        UniSyncBridge.lastAppliedRemoteHash = item.previewText.hashCode()
        UniSyncBridge.lastAppliedRemoteAtMs = System.currentTimeMillis()
        val clip = ClipData.newPlainText("UniSync (${item.originDeviceName})", item.previewText)
        cm.setPrimaryClip(clip)
    }

    private fun ensureNotificationChannel() {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
            val channel = NotificationChannel(
                CHANNEL_ID,
                "UniSync Background Sync",
                NotificationManager.IMPORTANCE_MIN
            ).apply {
                description = "Keeps end-to-end encrypted clipboard sync active"
                setShowBadge(false)
            }
            val nm = getSystemService(NotificationManager::class.java)
            nm.createNotificationChannel(channel)
            nm.createNotificationChannel(NotificationChannel(
                PAIRING_CHANNEL_ID, "UniSync pairing requests", NotificationManager.IMPORTANCE_DEFAULT
            ))
        }
    }

    private fun buildStatusNotification(text: String): Notification {
        val openIntent = Intent(this, MainActivity::class.java)
        val pi = PendingIntent.getActivity(
            this,
            0,
            openIntent,
            PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT
        )
        return NotificationCompat.Builder(this, CHANNEL_ID)
            .setContentTitle("UniSync")
            .setContentText(text)
            .setSmallIcon(R.drawable.ic_stat_unisync)
            .setOngoing(true)
            .setContentIntent(pi)
            .build()
    }

    companion object {
        private const val CHANNEL_ID = "unisync_sync_channel"
        private const val NOTIFICATION_ID = 14129
        private const val PAIRING_CHANNEL_ID = "unisync_pairing_requests"
        private const val PAIRING_NOTIFICATION_ID = 14130

        fun profileDirectory(context: Context): File = context.filesDir.resolve("unisync-data")

        fun start(context: Context): Boolean {
            if (!profileDirectory(context).isDirectory) return false
            val intent = Intent(context, UniSyncForegroundService::class.java)
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
                context.startForegroundService(intent)
            } else {
                context.startService(intent)
            }
            return true
        }
    }
}
