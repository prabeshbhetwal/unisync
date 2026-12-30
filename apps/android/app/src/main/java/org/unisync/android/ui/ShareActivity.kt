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
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.core.app.NotificationCompat
import androidx.lifecycle.ViewModel
import androidx.lifecycle.viewModelScope
import kotlinx.coroutines.Deferred
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.async
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.unisync.android.R
import org.unisync.android.clipboard.CaptureOutcome
import org.unisync.android.clipboard.CapturePayload
import org.unisync.android.clipboard.CaptureResult
import org.unisync.android.clipboard.ClipboardCapture
import org.unisync.android.clipboard.ShareBatch
import org.unisync.android.clipboard.attachmentBytes
import org.unisync.android.clipboard.notEnoughSpace
import org.unisync.android.clipboard.sharePayload
import org.unisync.android.nativebridge.UniSyncBridge
import org.unisync.android.service.UniSyncForegroundService
import org.unisync.android.ui.screens.ShareBottomSheet
import org.unisync.android.ui.screens.ShareDraft
import org.unisync.android.ui.screens.ShareSheetRepository
import org.unisync.android.ui.state.PendingShare
import org.unisync.android.ui.theme.UniSyncTheme
import org.unisync.android.ui.theme.rememberUniSyncPrefsState

private const val LARGE_SHARE_THRESHOLD_BYTES = 1_048_576L // 1 MiB
private const val SHARE_PROGRESS_NOTIFICATION_ID = 14135

/**
 * PRO-86 Wave 2 — compact bottom share sheet ingress.
 *
 * The activity is a translucent bottom-sheet host that rises over the source app. Tapping
 * outside or swiping down dismisses cleanly back to the source app without storing anything.
 * The same [ShareBottomSheet] component used for in-app sharing offers Clipboard, Circle and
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
                val saved by model.saved.collectAsState()
                val finished by model.finished.collectAsState()

                LaunchedEffect(finished) {
                    val message = finished ?: return@LaunchedEffect
                    Toast.makeText(applicationContext, message, Toast.LENGTH_SHORT).show()
                    finish()
                }

                LaunchedEffect(outcome) {
                    if (outcome?.pending == null) return@LaunchedEffect
                    withContext(Dispatchers.IO) {
                        if (UniSyncForegroundService.awaitEngine()) runCatching { UniSyncBridge.getStatus() }
                    }
                }

                val current = outcome
                when {
                    current == null -> ShareProgressSheet(onDismiss = { finish() })
                    current.pending != null -> {
                        ShareBottomSheet(
                            title = current.title,
                            preview = current.preview,
                            batch = saved,
                            pending = current.pending,
                            peers = status?.peers.orEmpty(),
                            repository = model.repository,
                            onDone = {},
                            onDismiss = { finish() },
                            retained = model.draft,
                            onPairDevice = {
                                startActivity(Intent(this@ShareActivity, MainActivity::class.java).apply {
                                    putExtra(UniSyncForegroundService.EXTRA_OPEN_TAB, UniSyncForegroundService.TAB_CIRCLE)
                                    addFlags(Intent.FLAG_ACTIVITY_SINGLE_TOP)
                                })
                            }
                        )
                    }
                    else -> LaunchedEffect(current) {
                        Toast.makeText(applicationContext, current.problem?.message, Toast.LENGTH_SHORT).show()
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
    ModalBottomSheet(
        onDismissRequest = onDismiss,
        containerColor = UniSyncTheme.colors.surface.base,
        contentColor = UniSyncTheme.colors.text.primary
    ) {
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
                "Preparing…",
                style = MaterialTheme.typography.titleSmall,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis
            )
        }
    }
}

/** Either content ready to share, or the [problem] that rules it out. */
internal data class ShareCaptureOutcome(
    val pending: PendingShare?,
    val title: String,
    val preview: String,
    val problem: CaptureResult? = null
)

internal class ShareCaptureModel(
    private val start: (Context) -> Boolean = UniSyncForegroundService::start,
    private val capture: suspend (Context, CapturePayload) -> CaptureOutcome = ClipboardCapture::captureForShare
) : ViewModel() {

    val outcome = MutableStateFlow<ShareCaptureOutcome?>(null)

    /** The stored clips, once the user has chosen to add them. */
    val saved = MutableStateFlow<ShareBatch?>(null)

    /** What to tell the user once the share is done. */
    val finished = MutableStateFlow<String?>(null)
    val repository = ShareSheetRepository()

    /** The choices and any send under way. They outlive a rotation, like the save they depend on. */
    var draft: ShareDraft? = null
        private set
    private var started = false
    private var saving: Deferred<ShareBatch?>? = null

    fun submit(context: Context, intent: Intent) {
        if (started) return
        started = true
        viewModelScope.launch {
            val payload = runCatching { intent.sharePayload() }.getOrNull()
            if (payload == null) {
                outcome.value = ShareCaptureOutcome(null, "", "", CaptureResult.FAILED)
                return@launch
            }
            val (title, preview) = withContext(Dispatchers.IO) { describePayload(context, payload) }
            val problem = when {
                payload.sensitive -> CaptureResult.SKIPPED
                payload.attachments.isEmpty() && payload.text.isEmpty() -> CaptureResult.EMPTY
                UniSyncForegroundService.isStoppedByUser(context) -> CaptureResult.SYNC_OFF
                !start(context) -> CaptureResult.UNAVAILABLE
                else -> null
            }
            val pending = if (problem == null) {
                PendingShare(payload.attachments, payload.caption, payload.text.map { it.text }) { teamOnly ->
                    save(context, payload.copy(teamOnly = teamOnly))
                }
            } else {
                null
            }
            if (pending != null) draft = ShareDraft(viewModelScope, repository, pending.caption) { finished.value = it }
            outcome.value = ShareCaptureOutcome(pending, title, preview, problem)
        }
    }

    /** Adds the content to UniSync once, however often it is asked for. A failed attempt can be repeated. */
    private suspend fun save(context: Context, payload: CapturePayload): ShareBatch? {
        val attempt = saving ?: viewModelScope.async(SupervisorJob(viewModelScope.coroutineContext[Job])) {
            withContext(Dispatchers.IO) { notEnoughSpace(context, payload.attachments) }?.let(::error)
            val totalBytes = withContext(Dispatchers.IO) { attachmentBytes(context, payload.attachments) }
            if (totalBytes > LARGE_SHARE_THRESHOLD_BYTES) {
                showShareProgressNotification(context, payload.attachments.size)
            }
            try {
                val (result, details) = capture(context, payload)
                check(result == CaptureResult.CAPTURED) { result.message }
                details?.let { ShareBatch(it.records, payload.teamOnly) }.also { saved.value = it }
            } finally {
                cancelShareProgressNotification(context)
            }
        }.also { saving = it }
        return try {
            attempt.await()
        } catch (e: Exception) {
            if (attempt.isCompleted) saving = null
            throw e
        }
    }

    /** Automatic title + preview for the shared content (no manual naming step). */
    private fun describePayload(context: Context, payload: CapturePayload): Pair<String, String> {
        if (payload.text.size > 1) {
            return "${payload.text.size} shared items" to payload.text.joinToString("\n") { it.text.take(80) }.take(280)
        }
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
