package org.unisync.android.ui

import android.app.NotificationManager
import android.content.Context
import android.content.Intent
import android.net.Uri
import android.os.Bundle
import android.provider.OpenableColumns
import android.view.WindowManager
import android.widget.Toast
import androidx.activity.ComponentActivity
import androidx.activity.viewModels
import androidx.core.app.NotificationCompat
import androidx.lifecycle.ViewModel
import androidx.lifecycle.lifecycleScope
import androidx.lifecycle.viewModelScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.filterNotNull
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.unisync.android.R
import org.unisync.android.clipboard.CaptureResult
import org.unisync.android.clipboard.ClipboardCapture
import org.unisync.android.clipboard.sharePayload
import org.unisync.android.service.UniSyncForegroundService

private const val LARGE_SHARE_THRESHOLD_BYTES = 1_048_576L // 1 MiB
private const val SHARE_PROGRESS_NOTIFICATION_ID = 14135

/** Keep the transient activity alive until its share URI grants have been used. */
class ShareActivity : ComponentActivity() {
    private val model by viewModels<ShareCaptureModel>()

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        window.addFlags(WindowManager.LayoutParams.FLAG_NOT_FOCUSABLE or WindowManager.LayoutParams.FLAG_NOT_TOUCHABLE)
        window.attributes = window.attributes.apply { alpha = 0f }
        window.setWindowAnimations(0)
        if (intent.action != Intent.ACTION_SEND && intent.action != Intent.ACTION_SEND_MULTIPLE) {
            finish()
            return
        }
        lifecycleScope.launch {
            val result = model.result.filterNotNull().first()
            Toast.makeText(applicationContext, result.message, Toast.LENGTH_SHORT).show()
            finish()
        }
    }

    override fun onResume() {
        super.onResume()
        if (!isFinishing) model.submit(applicationContext, intent)
    }
}

internal class ShareCaptureModel : ViewModel() {
    val result = MutableStateFlow<CaptureResult?>(null)
    private var started = false

    fun submit(context: Context, intent: Intent) {
        if (started) return
        started = true
        viewModelScope.launch {
            val payload = runCatching { intent.sharePayload() }.getOrNull()
            if (payload == null) {
                result.value = CaptureResult.FAILED
                return@launch
            }
            if (payload.sensitive) {
                result.value = CaptureResult.SKIPPED
                return@launch
            }
            if (payload.attachments.isEmpty() && payload.text.isEmpty()) {
                result.value = CaptureResult.EMPTY
                return@launch
            }
            if (!UniSyncForegroundService.start(context)) {
                result.value = CaptureResult.UNAVAILABLE
                return@launch
            }

            val totalBytes = if (payload.attachments.isNotEmpty()) {
                withContext(Dispatchers.IO) { estimateAttachmentBytes(context, payload.attachments) }
            } else {
                0L
            }
            val showProgress = totalBytes > LARGE_SHARE_THRESHOLD_BYTES
            if (showProgress) {
                Toast.makeText(context, "Adding ${payload.attachments.size} file(s) to UniSync…", Toast.LENGTH_SHORT).show()
                showShareProgressNotification(context, payload.attachments.size)
            }
            try {
                result.value = ClipboardCapture.capture(context, payload, "Android Share")
            } finally {
                if (showProgress) {
                    cancelShareProgressNotification(context)
                }
            }
        }
    }

    private fun estimateAttachmentBytes(context: Context, uris: List<Uri>): Long {
        var total = 0L
        for (uri in uris) {
            val size = runCatching {
                context.contentResolver.query(uri, arrayOf(OpenableColumns.SIZE), null, null, null)?.use { c ->
                    if (c.moveToFirst() && !c.isNull(0)) c.getLong(0) else 0L
                } ?: 0L
            }.getOrDefault(0L)
            if (size > 0L) total += size
        }
        return total
    }

    private fun showShareProgressNotification(context: Context, count: Int) {
        runCatching {
            val nm = context.getSystemService(NotificationManager::class.java) ?: return
            val notification = NotificationCompat.Builder(context, UniSyncForegroundService.TRANSFERS_CHANNEL_ID)
                .setSmallIcon(R.drawable.ic_stat_unisync)
                .setContentTitle("Adding to UniSync")
                .setContentText(if (count == 1) "Encrypting shared file…" else "Encrypting $count shared files…")
                .setProgress(0, 0, true)
                .setOngoing(true)
                .setOnlyAlertOnce(true)
                .build()
            nm.notify(SHARE_PROGRESS_NOTIFICATION_ID, notification)
        }
    }

    private fun cancelShareProgressNotification(context: Context) {
        runCatching {
            context.getSystemService(NotificationManager::class.java)?.cancel(SHARE_PROGRESS_NOTIFICATION_ID)
        }
    }
}
