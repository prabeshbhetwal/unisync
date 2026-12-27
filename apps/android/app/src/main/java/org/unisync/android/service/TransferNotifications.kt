package org.unisync.android.service

import android.app.Notification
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
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext
import org.unisync.android.R
import org.unisync.android.clipboard.ReceivedFiles
import org.unisync.android.clipboard.receivedAttachment
import org.unisync.android.clipboard.receivedFilesDirectory
import org.unisync.android.clipboard.shareIntent
import org.unisync.android.clipboard.viewIntent
import org.unisync.android.nativebridge.FileTransfer
import org.unisync.android.nativebridge.UniSyncBridge
import org.unisync.android.ui.MainActivity
import java.io.File
import java.util.Collections

/** Notifications for files arriving from paired devices: offers, progress and how each one ended. */
internal object TransferNotifications {
    const val OFFER_ID = 14131
    private const val TRANSFER_ID = 14139
    private const val PROGRESS_MIN_BYTES = 10L * 1024 * 1024
    private const val FLAGS = PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT
    private val settling = Mutex()
    private val inProgress = Collections.synchronizedSet(HashSet<String>())

    private fun manager(context: Context) = context.getSystemService(NotificationManager::class.java)

    private fun base(context: Context, publicTitle: String) =
        NotificationCompat.Builder(context, UniSyncForegroundService.TRANSFERS_CHANNEL_ID)
            .setSmallIcon(R.drawable.ic_stat_unisync)
            .setContentIntent(openTransfers(context))
            .setVisibility(NotificationCompat.VISIBILITY_PRIVATE)
            // Device and file names stay off the lock screen.
            .setPublicVersion(
                NotificationCompat.Builder(context, UniSyncForegroundService.TRANSFERS_CHANNEL_ID)
                    .setSmallIcon(R.drawable.ic_stat_unisync)
                    .setContentTitle(publicTitle)
                    .build()
            )

    private fun openTransfers(context: Context): PendingIntent = PendingIntent.getActivity(
        context,
        OFFER_ID,
        Intent(context, MainActivity::class.java)
            .putExtra(UniSyncForegroundService.EXTRA_OPEN_TAB, UniSyncForegroundService.TAB_SEND)
            .addFlags(Intent.FLAG_ACTIVITY_SINGLE_TOP or Intent.FLAG_ACTIVITY_CLEAR_TOP),
        FLAGS
    )

    fun offer(context: Context, offers: List<FileTransfer>): Notification {
        val only = offers.singleOrNull()
        val builder = base(context, "Incoming file").setAutoCancel(true).setOnlyAlertOnce(true)
        if (only == null) {
            return builder.setContentTitle("${offers.size} incoming file transfers")
                .setContentText("Open UniSync to accept or decline")
                .build()
        }
        fun action(label: String, action: String) = NotificationCompat.Action.Builder(
            0,
            label,
            PendingIntent.getBroadcast(
                context,
                OFFER_ID,
                Intent(context, TransferOfferActionReceiver::class.java)
                    .setAction(action)
                    .putExtra(TransferOfferActionReceiver.EXTRA_TRANSFER_ID, only.transferId),
                FLAGS
            )
        ).setAuthenticationRequired(true).build()
        return builder.setContentTitle("Incoming file from ${only.peerDeviceName}")
            .setContentText("${fileCount(only.totalFiles)} waiting for your approval")
            .addAction(action("Accept", TransferOfferActionReceiver.ACTION_ACCEPT))
            .addAction(action("Decline", TransferOfferActionReceiver.ACTION_DECLINE))
            .build()
    }

    /** Shows progress for large incoming files, and removes it when a transfer stops. */
    fun updateProgress(context: Context, transfers: List<FileTransfer>) {
        val running = transfers.filter {
            it.direction == "incoming" && it.status == "transferring" && it.totalBytes >= PROGRESS_MIN_BYTES
        }
        running.forEach { transfer ->
            inProgress += transfer.transferId
            val percent = (transfer.transferredBytes * 100 / transfer.totalBytes).toInt().coerceIn(0, 100)
            post(
                context,
                transfer,
                base(context, "Receiving a file")
                    .setContentTitle("Receiving ${fileCount(transfer.totalFiles)} from ${transfer.peerDeviceName}")
                    .setContentText("$percent%")
                    .setProgress(100, percent, false)
                    .setOnlyAlertOnce(true)
                    .setSilent(true)
                    .build()
            )
        }
        val ids = running.mapTo(HashSet()) { it.transferId }
        inProgress.toList().filter { it !in ids }.forEach {
            inProgress -= it
            runCatching { manager(context)?.cancel(it, TRANSFER_ID) }
        }
    }

    /** Stores and announces incoming transfers that ended since the last call. */
    suspend fun settleEnded(context: Context, transfers: List<FileTransfer>) = settling.withLock {
        ReceivedFiles.unsettled(context, transfers).forEach { transfer ->
            val notification = if (transfer.status == "completed") {
                received(context, transfer, ReceivedFiles.moveToDownloads(context, transfer))
            } else {
                failed(context, transfer)
            }
            ReceivedFiles.settle(context, transfer)
            post(context, transfer, notification)
        }
    }

    fun received(context: Context, transfer: FileTransfer, inDownloads: Boolean): Notification {
        val files = transfer.savedPaths.mapNotNull { path ->
            runCatching {
                receivedAttachment(context, ReceivedFiles.locate(context, transfer.transferId, path))
            }.getOrNull()
        }
        val what = transfer.savedPaths.singleOrNull()?.let { File(it).name } ?: fileCount(transfer.totalFiles)
        val builder = base(context, "File received")
            .setContentTitle("Received $what from ${transfer.peerDeviceName}")
            .setContentText(
                if (inDownloads) "Saved in Downloads/UniSync" else "Kept inside UniSync. Open UniSync to save a copy."
            )
            .setAutoCancel(true)
        fun action(label: String, intent: Intent) = builder.addAction(
            0,
            label,
            PendingIntent.getActivity(context, "$label:${transfer.transferId}".hashCode(), intent, FLAGS)
        )
        files.singleOrNull()?.let { action("Open", context.viewIntent(it)) }
        if (files.isNotEmpty()) action("Share", context.shareIntent(files))
        return builder.build()
    }

    fun failed(context: Context, transfer: FileTransfer): Notification = base(context, "A file didn't arrive")
        .setContentTitle("Couldn't receive ${fileCount(transfer.totalFiles)} from ${transfer.peerDeviceName}")
        .setContentText(transfer.error?.takeIf { it.isNotBlank() } ?: "Ask them to send it again")
        .setAutoCancel(true)
        .build()

    private fun post(context: Context, transfer: FileTransfer, notification: Notification) {
        runCatching { manager(context)?.notify(transfer.transferId, TRANSFER_ID, notification) }
    }

    private fun fileCount(count: Int) = if (count == 1) "1 file" else "$count files"
}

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
