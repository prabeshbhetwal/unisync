package org.unisync.android.ui

import android.content.Context
import android.content.Intent
import android.os.Bundle
import android.widget.Toast
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.activity.viewModels
import androidx.compose.runtime.LaunchedEffect
import androidx.lifecycle.ViewModel
import androidx.lifecycle.viewModelScope
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.unisync.android.clipboard.CapturePayload
import org.unisync.android.clipboard.CaptureResult
import org.unisync.android.clipboard.ClipboardCapture
import org.unisync.android.clipboard.capturePayload
import org.unisync.android.clipboard.sharePayload
import org.unisync.android.nativebridge.UniSyncBridge
import org.unisync.android.service.UniSyncForegroundService
import org.unisync.android.ui.components.E2eeStatusChip
import org.unisync.android.ui.components.UniSyncCard
import org.unisync.android.ui.components.UniSyncIcons
import org.unisync.android.ui.components.UniSyncMark
import org.unisync.android.ui.state.E2eeChipModel
import org.unisync.android.ui.state.E2eeState
import org.unisync.android.ui.state.buildE2eeChip
import org.unisync.android.ui.theme.UniSyncCaption
import org.unisync.android.ui.theme.UniSyncPrefsState
import org.unisync.android.ui.theme.UniSyncTheme
import org.unisync.android.ui.theme.rememberUniSyncPrefsState

private data class SharePreview(val typeLabel: String, val summary: String)

/** Android's Share target for text, links, images and file selections. */
class ShareActivity : ComponentActivity() {
    private val model by viewModels<ShareCaptureModel>()

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        enableEdgeToEdge()
        if (intent.action != Intent.ACTION_SEND && intent.action != Intent.ACTION_SEND_MULTIPLE) {
            finish()
            return
        }
        if (!UniSyncForegroundService.start(this)) {
            Toast.makeText(this, "Open UniSync to check setup, then share again.", Toast.LENGTH_LONG).show()
            startActivity(Intent(this, MainActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_CLEAR_TOP))
            finish()
            return
        }

        val payload = runCatching { intent.sharePayload() }.getOrElse { capturePayload(null) }
        model.submit(applicationContext, payload)
        setContent {
            val prefs: UniSyncPrefsState = rememberUniSyncPrefsState()
            val preview = remember(payload) { describe(payload) }
            val result = model.result
            LaunchedEffect(result) {
                if (result != null) {
                    delay(if (result == CaptureResult.CAPTURED) 1_100L else 3_200L)
                    finish()
                }
            }
            UniSyncTheme(themeMode = prefs.themeMode, accent = prefs.accent) {
                ShareSheet(preview = preview, result = result, chip = model.chip, onDismiss = ::finish)
            }
        }
    }

    private fun describe(payload: CapturePayload): SharePreview = when {
        payload.attachments.size > 1 -> SharePreview("Files", "${payload.attachments.size} shared files")
        payload.attachments.isNotEmpty() && payload.advertisedTypes.any { it.startsWith("image/") } ->
            SharePreview("Image", "Shared image")
        payload.attachments.isNotEmpty() -> SharePreview("File", "Shared file")
        payload.text.isNotEmpty() -> {
            val text = payload.text.first().text.trim()
            val link = text.startsWith("http://", true) || text.startsWith("https://", true)
            SharePreview(if (link) "Link" else "Text", text.take(160))
        }
        else -> SharePreview("Clip", "Nothing to send")
    }
}

internal class ShareCaptureModel : ViewModel() {
    var result by mutableStateOf<CaptureResult?>(null)
        private set
    var chip by mutableStateOf(E2eeChipModel(E2eeState.LOCAL_ONLY, "Local only", "Local only."))
        private set
    private var started = false

    fun submit(context: Context, payload: CapturePayload) {
        if (started) return
        started = true
        viewModelScope.launch {
            val captured = ClipboardCapture.capture(context, payload, "Android Share")
            chip = withContext(Dispatchers.IO) {
                val status = runCatching { UniSyncBridge.getStatus() }.getOrNull()
                buildE2eeChip(status, syncing = false, relayConfigured = false)
            }
            result = captured
        }
    }
}

@Composable
private fun ShareSheet(
    preview: SharePreview,
    result: CaptureResult?,
    chip: E2eeChipModel,
    onDismiss: () -> Unit
) {
    val c = UniSyncTheme.colors
    Box(
        modifier = Modifier
            .fillMaxSize()
            .background(c.scrim)
            .clickable(onClick = onDismiss),
        contentAlignment = Alignment.BottomCenter
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .clip(RoundedCornerShape(topStart = 28.dp, topEnd = 28.dp))
                .background(c.surface.base)
                .clickable(
                    interactionSource = remember { MutableInteractionSource() },
                    indication = null,
                    onClick = {}
                )
                .navigationBarsPadding()
                .padding(16.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp)
        ) {
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                UniSyncMark(size = 32.dp)
                Text(
                    "Send to your Circle",
                    style = MaterialTheme.typography.titleMedium,
                    color = c.text.primary,
                    modifier = Modifier.weight(1f)
                )
                E2eeStatusChip(model = chip, onClick = {})
            }
            UniSyncCard(modifier = Modifier.fillMaxWidth()) {
                Text(preview.typeLabel.uppercase(), style = UniSyncCaption, color = c.text.tertiary)
                Text(
                    preview.summary,
                    style = MaterialTheme.typography.bodyMedium,
                    color = c.text.primary,
                    maxLines = 3,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.padding(top = 4.dp)
                )
            }
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                when (result) {
                    null -> CircularProgressIndicator(
                        modifier = Modifier.size(20.dp),
                        strokeWidth = 2.dp,
                        color = c.accent.solid
                    )
                    CaptureResult.CAPTURED -> Icon(UniSyncIcons.CheckCircle, null, tint = c.status.success.fg, modifier = Modifier.size(20.dp))
                    else -> Icon(UniSyncIcons.Warning, null, tint = c.status.warning.fg, modifier = Modifier.size(20.dp))
                }
                Text(
                    text = result?.message ?: "Adding to UniSync…",
                    style = MaterialTheme.typography.labelLarge,
                    color = c.text.primary
                )
            }
        }
    }
}
