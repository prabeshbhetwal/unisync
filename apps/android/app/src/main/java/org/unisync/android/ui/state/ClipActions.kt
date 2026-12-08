package org.unisync.android.ui.state

import android.content.Context
import androidx.compose.material3.SnackbarDuration
import androidx.compose.material3.SnackbarHostState
import androidx.compose.material3.SnackbarResult
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.unisync.android.clipboard.ClipboardCapture
import org.unisync.android.clipboard.ClipboardFiles
import org.unisync.android.clipboard.LocalAttachment
import org.unisync.android.clipboard.copyAttachments
import org.unisync.android.clipboard.openAttachment
import org.unisync.android.clipboard.receivedAttachment
import org.unisync.android.clipboard.shareAttachments
import org.unisync.android.clipboard.writeTextClip
import org.unisync.android.nativebridge.PasteItem
import org.unisync.android.nativebridge.UniSyncBridge
import org.unisync.android.service.UniSyncForegroundService
import org.unisync.android.ui.theme.UniSyncPrefsState

internal enum class FileAction { OPEN, SAVE, SHARE, COPY }

/** UI-facing clip operations; every engine call runs off the main thread. */
class ClipActions internal constructor(
    private val context: Context,
    private val scope: CoroutineScope,
    private val snackbar: SnackbarHostState,
    private val prefs: UniSyncPrefsState,
    private val hasWindowFocus: () -> Boolean,
    private val chooseFile: (List<LocalAttachment>, FileAction) -> Unit
) {
    fun message(text: String) {
        scope.launch {
            snackbar.currentSnackbarData?.dismiss()
            snackbar.showSnackbar(text, duration = SnackbarDuration.Short)
        }
    }

    fun copy(item: PasteItem) {
        if (item.isAttachment) {
            withAttachments(item) { performFileAction(it, FileAction.COPY) }
        } else {
            val ok = runCatching { context.writeTextClip("UniSync", item.previewText, item.clipboardHtml) }.isSuccess
            message(if (ok) "Copied" else "Couldn't copy this clip")
        }
    }

    fun copyValue(value: String) {
        val ok = runCatching { context.writeTextClip("UniSync", value) }.isSuccess
        message(if (ok) "Copied" else "Couldn't copy this value")
    }

    fun togglePin(item: PasteItem) {
        scope.launch(Dispatchers.IO) {
            runCatching { UniSyncBridge.setPinned(item.id, !item.isPinned) }
        }
    }

    fun share(item: PasteItem) {
        if (item.isAttachment) {
            withAttachments(item) { performFileAction(it, FileAction.SHARE) }
        } else if (runCatching { shareText(context, item.previewText) }.isFailure) {
            message("Couldn't share this clip")
        }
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

    fun pullBlob(item: PasteItem) = withAttachments(item) { message("Files available on this device") }

    fun open(item: PasteItem) = withAttachments(item) { performFileAction(it, FileAction.OPEN) }

    fun save(item: PasteItem) = withAttachments(item) { performFileAction(it, FileAction.SAVE) }

    private fun withAttachments(item: PasteItem, action: (List<LocalAttachment>) -> Unit) {
        scope.launch {
            if (!item.blobCached) message("Downloading from your Circle…")
            try {
                action(ClipboardFiles.get(context, item))
            } catch (e: CancellationException) {
                throw e
            } catch (_: Exception) {
                message("Couldn't get this attachment. Check that the source device is online.")
            }
        }
    }

    internal fun transferFile(path: String, action: FileAction) {
        scope.launch {
            val file = withContext(Dispatchers.IO) { runCatching { receivedAttachment(context, path) }.getOrNull() }
            if (file == null) message("This file is unavailable")
            else performFileAction(listOf(file), action)
        }
    }

    internal fun performFileAction(files: List<LocalAttachment>, action: FileAction) {
        val result = runCatching {
            when (action) {
                FileAction.OPEN -> if (files.size == 1) context.openAttachment(files.first()) else chooseFile(files, action)
                FileAction.SAVE -> chooseFile(files, action)
                FileAction.SHARE -> context.shareAttachments(files)
                FileAction.COPY -> {
                    context.copyAttachments(files)
                    message(if (files.size == 1) "File copied" else "${files.size} files copied")
                }
            }
        }
        if (result.isFailure) {
            message(if (action == FileAction.OPEN) "Couldn't open this file. Try Save as or Share." else "Couldn't ${action.name.lowercase()} this file")
        }
    }

    fun captureNow() {
        val initial = ClipboardCapture.read(context)
        scope.launch {
            val (clip, result) = ClipboardCapture.retryEmptyRead(context, initial, hasWindowFocus)
            if (clip == null) message(result.message)
            else {
                UniSyncForegroundService.start(context)
                message(ClipboardCapture.capture(context, clip, "Android clipboard").message)
            }
        }
    }
}
