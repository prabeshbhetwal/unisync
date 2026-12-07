package org.unisync.android.ui.state

import android.content.ClipboardManager
import android.content.Context
import androidx.compose.material3.SnackbarDuration
import androidx.compose.material3.SnackbarHostState
import androidx.compose.material3.SnackbarResult
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.unisync.android.nativebridge.PasteItem
import org.unisync.android.nativebridge.UniSyncBridge
import org.unisync.android.service.ShizukuClipboardBridge
import org.unisync.android.ui.theme.UniSyncPrefsState
import java.io.File

/**
 * Reads the current Android clipboard (only permitted while UniSync has window focus on
 * Android 10+) and syncs it. Returns true when a non-blank clip was handed to the engine.
 */
fun captureClipboardNow(context: Context, sourceApp: String): Boolean {
    return runCatching {
        val cm = context.getSystemService(Context.CLIPBOARD_SERVICE) as ClipboardManager
        val clip = cm.primaryClip ?: return@runCatching false
        if (clip.itemCount == 0) return@runCatching false
        val sensitive = ShizukuClipboardBridge.isClipSensitive(clip.description)
        val item = clip.getItemAt(0)
        val text = item.coerceToText(context)?.toString()
        if (text.isNullOrBlank()) return@runCatching false
        UniSyncBridge.captureText(text, item.htmlText, sourceApp, sensitive)
        true
    }.getOrDefault(false)
}

/** UI-facing clip operations; every engine call runs off the main thread. */
class ClipActions(
    private val context: Context,
    private val scope: CoroutineScope,
    private val snackbar: SnackbarHostState,
    private val prefs: UniSyncPrefsState
) {
    fun message(text: String) {
        scope.launch {
            snackbar.currentSnackbarData?.dismiss()
            snackbar.showSnackbar(text, duration = SnackbarDuration.Short)
        }
    }

    fun copy(item: PasteItem, plainText: String = item.displayText()) {
        copyItemToClipboard(context, item, plainText)
        message("Copied")
    }

    fun togglePin(item: PasteItem) {
        scope.launch(Dispatchers.IO) {
            runCatching { UniSyncBridge.setPinned(item.id, !item.isPinned) }
        }
    }

    fun share(text: String) {
        runCatching { shareText(context, text) }
    }

    /** Removes from the feed now; the engine delete commits after the 60 s undo window. */
    fun delete(item: PasteItem) {
        PendingDeletes.schedule(item.id, prefs.localOnlyDeletes)
        scope.launch {
            snackbar.currentSnackbarData?.dismiss()
            val result = snackbar.showSnackbar(
                message = "Clip removed",
                actionLabel = "Undo",
                duration = SnackbarDuration.Long
            )
            if (result == SnackbarResult.ActionPerformed) PendingDeletes.undo(item.id)
        }
    }

    fun saveEditAsNew(text: String) {
        scope.launch {
            val ok = withContext(Dispatchers.IO) {
                runCatching {
                    UniSyncBridge.captureText(text, null, "UniSync Edit", false).optBoolean("ok", true)
                }.getOrDefault(false)
            }
            message(if (ok) "Saved as new clip" else "Couldn't save edit")
        }
    }

    fun pullBlob(item: PasteItem) {
        scope.launch {
            message("Downloading…")
            val ok = withContext(Dispatchers.IO) {
                runCatching {
                    val dir = File(context.cacheDir, "pulled").apply { mkdirs() }
                    val out = File(dir, item.fileName ?: item.id)
                    UniSyncBridge.pullBlob(item.id, out.absolutePath).optBoolean("ok", false)
                }.getOrDefault(false)
            }
            message(if (ok) "Downloaded to cache" else "Origin device offline")
        }
    }

    fun captureNow() {
        scope.launch {
            val ok = withContext(Dispatchers.IO) { captureClipboardNow(context, "UniSync Capture now") }
            message(if (ok) "Captured current clipboard" else "Clipboard is empty")
        }
    }
}
