package org.unisync.android.ui.state

import android.content.Context
import androidx.compose.material3.SnackbarDuration
import androidx.compose.material3.SnackbarHostState
import androidx.compose.material3.SnackbarResult
import androidx.compose.runtime.mutableStateMapOf
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.unisync.android.clipboard.CaptureResult
import org.unisync.android.clipboard.ClipboardCapture
import org.unisync.android.clipboard.ClipboardFiles
import org.unisync.android.clipboard.LocalAttachment
import org.unisync.android.clipboard.copyAttachments
import org.unisync.android.clipboard.openAttachment
import org.unisync.android.clipboard.receivedAttachment
import org.unisync.android.clipboard.shareAttachments
import org.unisync.android.clipboard.writeTextClip
import org.unisync.android.nativebridge.ClipboardDownloadMode
import org.unisync.android.nativebridge.ClipboardDownloadPolicy
import org.unisync.android.nativebridge.DetectedEntity
import org.unisync.android.nativebridge.PasteItem
import org.unisync.android.nativebridge.UniSyncBridge
import org.unisync.android.service.UniSyncForegroundService
import org.unisync.android.ui.theme.UniSyncPrefsState

internal enum class FileAction { OPEN, SAVE, SHARE, COPY }
enum class AttachmentRequest { DOWNLOAD, KEEP_OFFLINE }

/** UI-facing clip operations; every engine call runs off the main thread with tactile haptic feedback. */
class ClipActions internal constructor(
    private val context: Context,
    private val scope: CoroutineScope,
    private val snackbar: SnackbarHostState,
    private val prefs: UniSyncPrefsState,
    private val hasWindowFocus: () -> Boolean,
    private val hapticConfirm: () -> Unit = {},
    private val hapticReject: () -> Unit = {},
    private val onItemPromoted: (PasteItem) -> Unit = {},
    private val chooseFile: (List<LocalAttachment>, FileAction) -> Unit
) {
    private val attachmentRequests = mutableStateMapOf<String, AttachmentRequest>()

    fun confirmFeedback() = hapticConfirm()

    fun rejectFeedback() = hapticReject()

    fun message(text: String) {
        scope.launch {
            snackbar.currentSnackbarData?.dismiss()
            snackbar.showSnackbar(text, duration = SnackbarDuration.Short)
        }
    }

    private suspend fun hydrateText(item: PasteItem): Pair<String, String?>? {
        if (!withContext(Dispatchers.IO) { UniSyncBridge.visibleInWorkspace(item.id) }) {
            message("This clip is no longer available in the current Space")
            return null
        }
        val previewBytes = item.previewText.encodeToByteArray().size.toLong()
        if (item.totalSizeBytes <= previewBytes && item.clipboardHtml == null) {
            return item.previewText to item.clipboardHtml
        }
        val hydrated = withContext(Dispatchers.IO) {
            runCatching { UniSyncBridge.itemText(item.id) }.getOrNull()
        }
        if (!isVisible(item)) return null
        if (hydrated == null) {
            message("Couldn’t load the complete clip")
            return null
        }
        return (hydrated.text ?: item.previewText) to (hydrated.html ?: item.clipboardHtml)
    }

    private fun promoteInBackground(item: PasteItem) {
        scope.launch {
            val promoted = withContext(Dispatchers.IO) {
                runCatching { UniSyncBridge.promoteItem(item.id) }.getOrNull()
            }
            if (promoted != null) {
                onItemPromoted(promoted)
            }
        }
    }

    fun copy(item: PasteItem) {
        if (item.isAttachment) {
            withAttachments(item) { performFileAction(it, FileAction.COPY, sourceItem = item) }
        } else {
            scope.launch {
                val (fullText, fullHtml) = hydrateText(item) ?: return@launch
                val ok = runCatching { context.writeTextClip("UniSync", fullText, fullHtml) }.isSuccess
                if (ok) {
                    hapticConfirm()
                    promoteInBackground(item)
                } else {
                    hapticReject()
                }
                message(if (ok) "Copied" else "Couldn't copy this clip")
            }
        }
    }

    fun copyAsPlainText(item: PasteItem) {
        scope.launch {
            val (fullText, _) = hydrateText(item) ?: return@launch
            val ok = runCatching { context.writeTextClip("UniSync", fullText, html = null) }.isSuccess
            if (ok) {
                hapticConfirm()
                promoteInBackground(item)
            } else {
                hapticReject()
            }
            message(if (ok) "Copied as plain text" else "Couldn't copy this clip")
        }
    }

    private suspend fun isVisible(item: PasteItem): Boolean {
        val visible = withContext(Dispatchers.IO) { UniSyncBridge.visibleInWorkspace(item.id) }
        if (!visible) message("This clip is no longer available in the current Space")
        return visible
    }

    private fun whenVisible(item: PasteItem?, action: () -> Unit) {
        scope.launch {
            if (item == null || isVisible(item)) action()
        }
    }

    fun copyValue(value: String, sourceItem: PasteItem? = null) = whenVisible(sourceItem) {
        val ok = runCatching { context.writeTextClip("UniSync", value) }.isSuccess
        if (ok) {
            hapticConfirm()
            sourceItem?.let { promoteInBackground(it) }
        } else {
            hapticReject()
        }
        message(if (ok) "Copied" else "Couldn't copy this value")
    }

    fun copyCleanUrl(item: PasteItem) = whenVisible(item) {
        val raw = item.displayText().trim()
        val cleaned = cleanTrackingUrl(raw)
        val ok = runCatching { context.writeTextClip("UniSync", cleaned) }.isSuccess
        if (ok) {
            hapticConfirm()
            promoteInBackground(item)
            message(if (cleaned != raw) "Clean URL copied" else "URL copied")
        } else {
            hapticReject()
            message("Couldn't copy this URL")
        }
    }

    fun raiseDownloadLimitForItem(item: PasteItem) {
        val nextBytes = nextDownloadLimitBytes(item.totalSizeBytes)
        val nextMiB = (nextBytes / 1_048_576L).coerceAtLeast(1L)
        scope.launch {
            val result = withContext(Dispatchers.IO) {
                runCatching {
                    check(UniSyncBridge.clipboardDownloadPolicy().effective.canRaiseLimitFor(item.totalSizeBytes))
                    UniSyncBridge.setClipboardDownloadPolicy(
                        ClipboardDownloadPolicy(ClipboardDownloadMode.SIZE_LIMIT, nextBytes),
                        applyToCircle = false
                    )
                }
            }
            if (result.isSuccess) {
                hapticConfirm()
                message("Auto-sync limit raised to $nextMiB MB")
                if (item.isAttachment && !item.blobCached) {
                    requestAttachment(item, AttachmentRequest.DOWNLOAD)
                }
            } else {
                hapticReject()
                message("Couldn't update the auto-sync limit")
            }
        }
    }

    fun extractImageOcr(item: PasteItem) = whenVisible(item) {
        val existing = item.ocrText?.trim()
        if (!existing.isNullOrEmpty()) {
            val ok = runCatching { context.writeTextClip("UniSync OCR", existing) }.isSuccess
            if (ok) {
                hapticConfirm()
                promoteInBackground(item)
                message("Extracted text copied")
            } else {
                hapticReject()
                message("Couldn't copy extracted text")
            }
            return@whenVisible
        }
        if (item.isAttachment && !item.blobCached) {
            requestAttachment(item, AttachmentRequest.DOWNLOAD)
            return@whenVisible
        }
        hapticConfirm()
        message("OCR text syncs automatically when extracted on a paired desktop.")
    }

    fun copyOtp(item: PasteItem, burnAfterPaste: Boolean = false) {
        val otp = item.otpInfo ?: return copy(item)
        scope.launch {
            if (!isVisible(item)) return@launch
            val ok = runCatching {
                context.writeTextClip("UniSync Code", otp.normalizedCode, sensitive = true)
            }.isSuccess
            if (!ok) {
                hapticReject()
                message("Couldn't copy verification code")
                return@launch
            }
            hapticConfirm()
            val consumed = withContext(Dispatchers.IO) {
                runCatching { UniSyncBridge.consumeOtp(item.id, burnAfterPaste).optBoolean("ok") }.getOrDefault(false)
            }
            message(when {
                !burnAfterPaste -> "Verification code copied"
                consumed -> "Code copied & burned"
                else -> "Code copied but could not be burned"
            })
        }
    }

    fun burnOtp(item: PasteItem) {
        hapticConfirm()
        scope.launch {
            val ok = withContext(Dispatchers.IO) {
                runCatching { UniSyncBridge.consumeOtp(item.id, burn = true).optBoolean("ok", false) }
                    .getOrDefault(false)
            }
            if (ok) {
                message("Verification code burned")
            } else {
                hapticReject()
                message("Couldn't burn verification code")
            }
        }
    }

    fun dismissOtp(item: PasteItem, suppressSender: Boolean = true) {
        hapticConfirm()
        scope.launch {
            val ok = withContext(Dispatchers.IO) {
                runCatching { UniSyncBridge.dismissOtp(item.id, suppressSender = suppressSender).optBoolean("ok", false) }
                    .getOrDefault(false)
            }
            if (ok) {
                message(if (suppressSender) "Dismissed · sender muted for OTPs" else "Marked as not an OTP")
            } else {
                hapticReject()
                message("Couldn't dismiss verification code")
            }
        }
    }

    fun activateEntity(entity: DetectedEntity, sourceItem: PasteItem? = null) = whenVisible(sourceItem) {
        if (!entity.actionUrl.isNullOrBlank() && openEntityAction(context, entity)) {
            hapticConfirm()
        } else {
            copyValue(entity.value, sourceItem = sourceItem)
        }
    }

    fun togglePin(item: PasteItem) {
        hapticConfirm()
        scope.launch(Dispatchers.IO) {
            runCatching { UniSyncBridge.setPinned(item.id, !item.isPinned) }
        }
    }

    fun share(item: PasteItem) {
        if (item.isAttachment) {
            withAttachments(item) { performFileAction(it, FileAction.SHARE) }
        } else {
            scope.launch {
                val (fullText, _) = hydrateText(item) ?: return@launch
                if (runCatching { shareText(context, fullText) }.isFailure) {
                    hapticReject()
                    message("Couldn't share this clip")
                }
            }
        }
    }

    /** Removes from the feed now; the engine delete commits after the 60 s undo window. */
    fun delete(item: PasteItem) {
        hapticConfirm()
        PendingDeletes.schedule(item.id, prefs.localOnlyDeletes)
        scope.launch {
            snackbar.currentSnackbarData?.dismiss()
            val result = snackbar.showSnackbar(
                message = "Clip removed",
                actionLabel = "Undo",
                duration = SnackbarDuration.Long
            )
            if (result == SnackbarResult.ActionPerformed) {
                hapticConfirm()
                PendingDeletes.undo(item.id)
            }
        }
    }

    fun editClip(item: PasteItem, newText: String) {
        scope.launch {
            val ok = withContext(Dispatchers.IO) {
                runCatching {
                    UniSyncBridge.editText(item.id, newText).optBoolean("ok", false)
                }.getOrDefault(false)
            }
            if (ok) hapticConfirm() else hapticReject()
            message(if (ok) "Clip updated" else "Couldn't save edit")
        }
    }

    fun saveEditAsNew(text: String) {
        scope.launch {
            val ok = withContext(Dispatchers.IO) {
                runCatching {
                    UniSyncBridge.captureText(text, null, "UniSync Edit", false).optBoolean("ok", true)
                }.getOrDefault(false)
            }
            if (ok) hapticConfirm() else hapticReject()
            message(if (ok) "Saved as new clip" else "Couldn't save edit")
        }
    }

    fun updateTags(item: PasteItem, tags: List<String>) {
        val clean = tags.map { it.trim() }.filter { it.isNotEmpty() }.distinct()
        scope.launch {
            val ok = withContext(Dispatchers.IO) {
                runCatching {
                    UniSyncBridge.setTags(item.id, clean).optBoolean("ok", false)
                }.getOrDefault(false)
            }
            if (ok) hapticConfirm() else hapticReject()
            if (!ok) message("Couldn't update tags")
        }
    }

    fun attachmentRequest(item: PasteItem): AttachmentRequest? = attachmentRequests[item.id]

    fun requestAttachment(item: PasteItem, request: AttachmentRequest) {
        if (!item.isAttachment || item.id in attachmentRequests) return
        attachmentRequests[item.id] = request
        scope.launch {
            try {
                if (!isVisible(item)) return@launch
                when (request) {
                    AttachmentRequest.DOWNLOAD -> {
                        ClipboardFiles.get(context, item)
                        hapticConfirm()
                        message("Download complete")
                    }
                    AttachmentRequest.KEEP_OFFLINE -> {
                        withContext(Dispatchers.IO) { UniSyncBridge.keepClipboardItemOffline(item.id) }
                        hapticConfirm()
                        message("Kept offline on this device")
                    }
                }
            } catch (e: CancellationException) {
                throw e
            } catch (_: Exception) {
                hapticReject()
                message("Couldn't get this attachment. Check that a device with a copy is online.")
            } catch (_: UnsatisfiedLinkError) {
                hapticReject()
                message("Keep offline is unavailable in this build.")
            } finally {
                attachmentRequests.remove(item.id)
            }
        }
    }

    fun open(item: PasteItem) = withAttachments(item) { performFileAction(it, FileAction.OPEN) }

    fun save(item: PasteItem) = withAttachments(item) { performFileAction(it, FileAction.SAVE) }

    private fun withAttachments(item: PasteItem, action: (List<LocalAttachment>) -> Unit) {
        scope.launch {
            if (!item.blobCached) message("Downloading from your Circle…")
            try {
                val files = ClipboardFiles.get(context, item)
                if (isVisible(item)) action(files)
            } catch (e: CancellationException) {
                throw e
            } catch (_: Exception) {
                hapticReject()
                message("Couldn't get this attachment. Check that the source device is online.")
            }
        }
    }

    internal fun transferFile(path: String, action: FileAction) {
        scope.launch {
            val file = withContext(Dispatchers.IO) { runCatching { receivedAttachment(context, path) }.getOrNull() }
            if (file == null) {
                hapticReject()
                message("This file is unavailable")
            } else {
                performFileAction(listOf(file), action)
            }
        }
    }

    internal fun performFileAction(
        files: List<LocalAttachment>,
        action: FileAction,
        sourceItem: PasteItem? = null
    ) {
        val result = runCatching {
            when (action) {
                FileAction.OPEN -> if (files.size == 1) context.openAttachment(files.first()) else chooseFile(files, action)
                FileAction.SAVE -> chooseFile(files, action)
                FileAction.SHARE -> context.shareAttachments(files)
                FileAction.COPY -> {
                    context.copyAttachments(files)
                    hapticConfirm()
                    sourceItem?.let { promoteInBackground(it) }
                    message(if (files.size == 1) "File copied" else "${files.size} files copied")
                }
            }
        }
        if (result.isFailure) {
            hapticReject()
            message(if (action == FileAction.OPEN) "Couldn't open this file. Try Save as or Share." else "Couldn't ${action.name.lowercase()} this file")
        }
    }

    fun captureNow() {
        val initial = ClipboardCapture.read(context)
        scope.launch {
            val (clip, result) = ClipboardCapture.retryEmptyRead(context, initial, hasWindowFocus)
            if (clip == null) {
                hapticReject()
                message(result.message)
            } else {
                UniSyncForegroundService.start(context)
                val captureResult = ClipboardCapture.capture(context, clip, "Android clipboard")
                if (captureResult == CaptureResult.CAPTURED || captureResult == CaptureResult.ALREADY_CAPTURED) {
                    hapticConfirm()
                } else {
                    hapticReject()
                }
                message(captureResult.message)
            }
        }
    }
}
