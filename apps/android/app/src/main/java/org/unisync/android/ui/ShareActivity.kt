package org.unisync.android.ui

import android.app.NotificationManager
import android.content.Context
import android.content.Intent
import android.net.Uri
import android.os.Bundle
import android.provider.OpenableColumns
import android.widget.Toast
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.activity.viewModels
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.core.app.NotificationCompat
import androidx.lifecycle.ViewModel
import androidx.lifecycle.viewModelScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.unisync.android.R
import org.unisync.android.clipboard.CapturePayload
import org.unisync.android.clipboard.CaptureResult
import org.unisync.android.clipboard.ClipboardCapture
import org.unisync.android.clipboard.ShareCaptureDetails
import org.unisync.android.clipboard.sharePayload
import org.unisync.android.nativebridge.UniSyncBridge
import org.unisync.android.service.UniSyncForegroundService
import org.unisync.android.ui.screens.ShareBottomSheet
import org.unisync.android.ui.screens.ShareSheetRepository
import org.unisync.android.ui.theme.UniSyncTheme
import org.unisync.android.ui.theme.rememberUniSyncPrefsState

private const val LARGE_SHARE_THRESHOLD_BYTES = 1_048_576L // 1 MiB
private const val SHARE_PROGRESS_NOTIFICATION_ID = 14135

/**
 * PRO-86 Wave 2 — compact bottom share sheet ingress.
 *
 * The activity is a translucent bottom-sheet host that rises over the source app. Tapping
 * outside or swiping down dismisses cleanly back to the source app. After the capture lands,
 * the same [ShareBottomSheet] component used for in-app sharing offers Clipboard, Circle and
 * Teams destinations.
 */
class ShareActivity : ComponentActivity() {
    private val model by viewModels<ShareCaptureModel>()

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        if (intent.action != Intent.ACTION_SEND && intent.action != Intent.ACTION_SEND_MULTIPLE) {
            finish()
            return
        }
        setContent {
            val prefs = rememberUniSyncPrefsState()
            UniSyncTheme(themeMode = prefs.themeMode, accent = prefs.accent) {
                val outcome by model.outcome.collectAsState()
                val status by UniSyncBridge.status.collectAsState()
                val repository = remember { ShareSheetRepository() }

                LaunchedEffect(Unit) {
                    withContext(Dispatchers.IO) { runCatching { UniSyncBridge.getStatus() } }
                }

                val current = outcome
                when {
                    current == null -> ShareProgressSheet(onDismiss = { finish() })
                    current.result == CaptureResult.CAPTURED && current.details != null -> {
                        ShareBottomSheet(
                            title = current.title,
                            preview = current.preview,
                            itemIds = listOf(current.details.itemId),
                            captureTicket = current.details.ticket,
                            peers = status?.peers.orEmpty(),
                            repository = repository,
                            onDone = { message ->
                                Toast.makeText(applicationContext, message, Toast.LENGTH_SHORT).show()
                                finish()
                            },
                            onDismiss = { finish() }
                        )
                    }
                    else -> LaunchedEffect(current) {
                        Toast.makeText(applicationContext, current.result.message, Toast.LENGTH_SHORT).show()
                        finish()
                    }
                }
            }
        }
    }

    override fun onResume() {
        super.onResume()
        if (!isFinishing) model.submit(applicationContext, intent)
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun ShareProgressSheet(onDismiss: () -> Unit) {
    ModalBottomSheet(onDismissRequest = onDismiss) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = 24.dp)
                .padding(bottom = 40.dp),
            horizontalAlignment = Alignment.CenterHorizontally,
            verticalArrangement = Arrangement.spacedBy(16.dp)
        ) {
            CircularProgressIndicator(modifier = Modifier.size(28.dp), strokeWidth = 2.5.dp)
            Text(
                "Adding to UniSync…",
                style = MaterialTheme.typography.titleSmall,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis
            )
        }
    }
}

internal data class ShareCaptureOutcome(
    val result: CaptureResult,
    val details: ShareCaptureDetails?,
    val title: String,
    val preview: String
)

internal class ShareCaptureModel : ViewModel() {
    val outcome = MutableStateFlow<ShareCaptureOutcome?>(null)
    private var started = false

    fun submit(context: Context, intent: Intent) {
        if (started) return
        started = true
        viewModelScope.launch {
            val payload = runCatching { intent.sharePayload() }.getOrNull()
            if (payload == null) {
                outcome.value = ShareCaptureOutcome(CaptureResult.FAILED, null, "", "")
                return@launch
            }
            val (title, preview) = describePayload(context, payload)
            if (payload.sensitive) {
                outcome.value = ShareCaptureOutcome(CaptureResult.SKIPPED, null, title, preview)
                return@launch
            }
            if (payload.attachments.isEmpty() && payload.text.isEmpty()) {
                outcome.value = ShareCaptureOutcome(CaptureResult.EMPTY, null, title, preview)
                return@launch
            }
            if (!UniSyncForegroundService.start(context)) {
                outcome.value = ShareCaptureOutcome(CaptureResult.UNAVAILABLE, null, title, preview)
                return@launch
            }

            val totalBytes = if (payload.attachments.isNotEmpty()) {
                withContext(Dispatchers.IO) { estimateAttachmentBytes(context, payload.attachments) }
            } else {
                0L
            }
            if (totalBytes > LARGE_SHARE_THRESHOLD_BYTES) {
                showShareProgressNotification(context, payload.attachments.size)
            }
            try {
                val result = ClipboardCapture.capture(context, payload, "Android Share")
                val details = if (result == CaptureResult.CAPTURED) {
                    ClipboardCapture.consumeLastShareCapture()
                } else null
                outcome.value = ShareCaptureOutcome(result, details, title, preview)
            } finally {
                cancelShareProgressNotification(context)
            }
        }
    }

    /** Automatic title + preview for the shared content (no manual naming step). */
    private fun describePayload(context: Context, payload: CapturePayload): Pair<String, String> {
        val text = payload.text.firstOrNull()?.text?.takeIf { it.isNotBlank() }
        if (text != null) {
            val title = text.lineSequence().firstOrNull()?.trim()?.take(80)?.ifBlank { null }
                ?: "Shared text"
            return title to text.take(280)
        }
        val names = payload.attachments.map { displayName(context, it) }
        val title = when (names.size) {
            0 -> "Shared content"
            1 -> names.first()
            else -> "${names.size} files"
        }
        return title to names.take(3).joinToString(", ")
    }

    private fun displayName(context: Context, uri: Uri): String =
        runCatching {
            context.contentResolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME), null, null, null)?.use { c ->
                if (c.moveToFirst() && !c.isNull(0)) c.getString(0) else null
            }
        }.getOrNull() ?: uri.lastPathSegment ?: "Attachment"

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
