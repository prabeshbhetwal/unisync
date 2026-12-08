package org.unisync.android.ui

import android.content.Intent
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.provider.OpenableColumns
import android.widget.Toast
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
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
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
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
import java.io.File

private enum class SharePhase { SENDING, DONE, FAILED }

private data class SharePreview(val typeLabel: String, val summary: String)

/**
 * Layer 1a: Android Share Sheet ingress (supports text, links, images, single & multi-file
 * ACTION_SEND_MULTIPLE shares using constant-RAM 256 KiB streaming).
 */
class ShareActivity : ComponentActivity() {

    private var phase by mutableStateOf(SharePhase.SENDING)
    private var chip by mutableStateOf(
        E2eeChipModel(E2eeState.LOCAL_ONLY, "Local only", "Local only.")
    )

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        enableEdgeToEdge()
        val action = intent?.action
        val mime = intent?.type ?: "text/plain"
        if (action != Intent.ACTION_SEND && action != Intent.ACTION_SEND_MULTIPLE) {
            finish()
            return
        }
        if (!UniSyncForegroundService.start(this)) {
            Toast.makeText(this, "Set up UniSync first, then share again.", Toast.LENGTH_LONG).show()
            startActivity(Intent(this, MainActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_CLEAR_TOP))
            finish()
            return
        }

        val sharedText = if (action == Intent.ACTION_SEND) intent.getStringExtra(Intent.EXTRA_TEXT) else null
        val singleUri: Uri? = if (action == Intent.ACTION_SEND && sharedText.isNullOrBlank()) readStreamUri() else null
        val multiUris: List<Uri> = if (action == Intent.ACTION_SEND_MULTIPLE) readStreamUris() else emptyList()
        val preview = describe(sharedText, singleUri, multiUris, mime)

        setContent {
            val prefs: UniSyncPrefsState = rememberUniSyncPrefsState()
            UniSyncTheme(themeMode = prefs.themeMode, accent = prefs.accent) {
                ShareSheet(preview = preview, phase = phase, chip = chip, onDismiss = { finish() })
            }
        }

        CoroutineScope(Dispatchers.IO).launch {
            val ok = runCatching {
                when {
                    !sharedText.isNullOrBlank() -> {
                        UniSyncBridge.captureText(sharedText, null, "Android Share", false)
                    }
                    singleUri != null -> {
                        handleSharedUri(singleUri, mime)
                    }
                    multiUris.isNotEmpty() -> {
                        multiUris.forEach { uri -> handleSharedUri(uri, mime) }
                    }
                }
                Unit
            }.isSuccess
            val status = runCatching { UniSyncBridge.getStatus() }.getOrNull()
            val model = buildE2eeChip(status, syncing = false, relayConfigured = false)
            withContext(Dispatchers.Main) {
                chip = model
                phase = if (ok) SharePhase.DONE else SharePhase.FAILED
            }
            delay(if (ok) 1_100L else 2_200L)
            withContext(Dispatchers.Main) {
                if (!isFinishing) finish()
                Unit
            }
        }
    }

    private fun readStreamUri(): Uri? =
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            intent.getParcelableExtra(Intent.EXTRA_STREAM, Uri::class.java)
        } else {
            @Suppress("DEPRECATION")
            intent.getParcelableExtra(Intent.EXTRA_STREAM)
        }

    private fun readStreamUris(): List<Uri> =
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            intent.getParcelableArrayListExtra(Intent.EXTRA_STREAM, Uri::class.java).orEmpty()
        } else {
            @Suppress("DEPRECATION")
            intent.getParcelableArrayListExtra<Uri>(Intent.EXTRA_STREAM).orEmpty()
        }

    private fun describe(text: String?, uri: Uri?, multi: List<Uri>, mime: String): SharePreview = when {
        !text.isNullOrBlank() -> {
            val isUrl = text.trim().startsWith("http://") || text.trim().startsWith("https://")
            SharePreview(if (isUrl) "Link" else "Text", text.trim().take(160))
        }
        multi.isNotEmpty() -> SharePreview("Files", "${multi.size} shared files")
        uri != null && mime.startsWith("image/") -> SharePreview("Image", displayName(uri) ?: "Shared image")
        uri != null -> SharePreview("File", displayName(uri) ?: "Shared file")
        else -> SharePreview("Clip", "Nothing to send")
    }

    private fun displayName(uri: Uri): String? = runCatching {
        contentResolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME), null, null, null)?.use { cursor ->
            if (cursor.moveToFirst()) cursor.getString(0) else null
        }
    }.getOrNull()

    private fun resolveDisplayName(uri: Uri): String {
        val raw = displayName(uri)
        if (!raw.isNullOrBlank()) {
            return raw.replace('/', '_').replace('\\', '_')
        }
        return "shared-${System.currentTimeMillis()}.bin"
    }

    private fun handleSharedUri(uri: Uri, mime: String) {
        val fileName = resolveDisplayName(uri)
        val outDir = File(cacheDir, "shared-stream").apply { mkdirs() }
        val cacheFile = File(outDir, fileName)
        contentResolver.openInputStream(uri)?.use { input ->
            cacheFile.outputStream().use { output ->
                input.copyTo(output, bufferSize = 256 * 1024)
            }
        } ?: return

        if (mime.startsWith("image/") && cacheFile.length() <= 16L * 1024L * 1024L) {
            UniSyncBridge.captureImage(cacheFile.readBytes(), mime, "Android Share")
            cacheFile.delete()
        } else {
            UniSyncBridge.captureFile(cacheFile.absolutePath, "Android Share")
        }
    }
}

@Composable
private fun ShareSheet(
    preview: SharePreview,
    phase: SharePhase,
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
                when (phase) {
                    SharePhase.SENDING -> CircularProgressIndicator(
                        modifier = Modifier.size(20.dp),
                        strokeWidth = 2.dp,
                        color = c.accent.solid
                    )
                    SharePhase.DONE -> Icon(UniSyncIcons.CheckCircle, null, tint = c.status.success.fg, modifier = Modifier.size(20.dp))
                    SharePhase.FAILED -> Icon(UniSyncIcons.Warning, null, tint = c.status.warning.fg, modifier = Modifier.size(20.dp))
                }
                Text(
                    text = when (phase) {
                        SharePhase.SENDING -> "Encrypting and sending…"
                        SharePhase.DONE -> "Sent · end-to-end encrypted"
                        SharePhase.FAILED -> "Couldn't send. Open UniSync to check your Circle."
                    },
                    style = MaterialTheme.typography.labelLarge,
                    color = c.text.primary
                )
            }
        }
    }
}
