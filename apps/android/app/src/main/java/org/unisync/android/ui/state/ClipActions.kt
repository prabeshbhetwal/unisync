package org.unisync.android.ui.state

import android.content.Context
import androidx.compose.material3.SnackbarDuration
import androidx.compose.material3.SnackbarHostState
import androidx.compose.material3.SnackbarResult
import androidx.compose.runtime.mutableStateMapOf
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.unisync.android.clipboard.CaptureResult
import org.unisync.android.clipboard.ClipboardCapture
import org.unisync.android.clipboard.ClipboardFiles
import org.unisync.android.clipboard.LastLocalCopy
import org.unisync.android.clipboard.LocalAttachment
import org.unisync.android.clipboard.ReceivedFiles
import org.unisync.android.clipboard.copyAttachments
import org.unisync.android.clipboard.openAttachment
import org.unisync.android.clipboard.receivedAttachment
import org.unisync.android.clipboard.shareAttachments
import org.unisync.android.clipboard.writeItemClip
import org.unisync.android.clipboard.writeTextClip
import org.unisync.android.nativebridge.ClipboardDownloadMode
import org.unisync.android.nativebridge.ClipboardDownloadPolicy
import org.unisync.android.nativebridge.DetectedEntity
import org.unisync.android.nativebridge.ItemText
import org.unisync.android.nativebridge.PasteItem
import org.unisync.android.nativebridge.UniSyncBridge
import org.unisync.android.nativebridge.codeUseMessage
import org.unisync.android.nativebridge.codeWasBurned
import org.unisync.android.service.UniSyncForegroundService
import org.unisync.android.ui.theme.UniSyncPrefsState

internal enum class FileAction { OPEN, SAVE, SHARE, COPY }
enum class AttachmentRequest { DOWNLOAD, KEEP_OFFLINE }

internal const val DELETE_UNDO_LABEL = "Undo"

/** A background result can replace a status message, but must wait for a pending deletion decision. */
internal suspend fun SnackbarHostState.showClipResult(
    message: String,
    actionLabel: String? = null,
    duration: SnackbarDuration = SnackbarDuration.Short
): SnackbarResult {
    currentSnackbarData?.takeUnless { it.visuals.actionLabel == DELETE_UNDO_LABEL }?.dismiss()
    return showSnackbar(message, actionLabel = actionLabel, duration = duration)
}

/** UI-facing clip operations; every engine call runs off the main thread with tactile haptic feedback. */
class ClipActions internal constructor(
    internal val context: Context,
    internal val scope: CoroutineScope,
    internal val snackbar: SnackbarHostState,
    internal val prefs: UniSyncPrefsState,
    private val hasWindowFocus: () -> Boolean,
    private val hapticConfirm: () -> Unit = {},
    private val hapticReject: () -> Unit = {},
    private val onItemPromoted: (PasteItem) -> Unit = {},
    private val loadText: (String) -> ItemText? = UniSyncBridge::itemText,
    private val chooseFile: (List<LocalAttachment>, FileAction) -> Unit
) {
    private val attachmentRequests = mutableStateMapOf<String, AttachmentRequest>()
    internal val localOnlyDeletes get() = prefs.localOnlyDeletes

    private var lastSuccessfulRequest = 0L

    internal fun tryCopy(request: Long?, failure: String, write: () -> Boolean): Boolean {
        val copied = runCatching(write).getOrElse {
            hapticReject()
            message(failure)
            return false
        }
        if (copied) {
            if (request != null) lastSuccessfulRequest = request
            hapticConfirm()
        } else if (request == null || request > lastSuccessfulRequest) {
            // A later successful tap here already showed its own confirmation.
            message("A newer clip was copied")
        }
        return copied
    }

    fun confirmFeedback() = hapticConfirm()

    fun rejectFeedback() = hapticReject()

    fun message(text: String) {
        scope.launch { snackbar.showClipResult(text) }
    }

    internal suspend fun hydrateText(item: PasteItem): Pair<String, String?>? {
        if (!isVisible(item)) return null
        if (item.previewIsWholeText) {
            return item.previewText to item.clipboardHtml
        }
        val hydrated = withContext(Dispatchers.IO) {
            runCatching { loadText(item.id) }.getOrNull()
        }
        if (!isVisible(item)) return null
        if (hydrated?.text == null) {
            message("Couldn’t load the complete clip")
            return null
        }
        return hydrated.text to hydrated.html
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
        if (item.otpInfo != null) return copyOtp(item)
        if (item.isAttachment) {
            val request = LastLocalCopy.beginCopy()
            withAttachments(item) {
                performFileAction(it, FileAction.COPY, sourceItem = item, request = request)
            }
        } else {
            copyText(item, plain = false)
        }
    }

    fun copyAsPlainText(item: PasteItem) {
        if (item.otpInfo != null) return copyOtp(item)
        copyText(item, plain = true)
    }

    private fun copyText(item: PasteItem, plain: Boolean) {
        val request = LastLocalCopy.beginCopy()
        scope.launch {
            val (fullText, fullHtml) = hydrateText(item) ?: return@launch
            val copied = tryCopy(request, "Couldn't copy this clip") {
                context.writeItemClip(item, fullText, if (plain) null else fullHtml, request)
            }
            if (copied) {
                promoteInBackground(item)
                message(if (plain) "Copied as plain text" else "Copied")
            }
        }
    }

    private suspend fun isVisible(item: PasteItem): Boolean {
        val visible = withContext(Dispatchers.IO) { UniSyncBridge.visibleInWorkspace(item.id) }
        if (!visible) message("This clip is no longer available in the current Space")
        return visible
    }

    internal fun whenVisible(item: PasteItem, action: () -> Unit) {
        scope.launch {
            if (isVisible(item)) action()
        }
    }

    fun copyValue(
        value: String,
        sourceItem: PasteItem,
        promote: Boolean = sourceItem.kind() == ClipKind.COLOR
    ) {
        val request = LastLocalCopy.beginCopy()
        whenVisible(sourceItem) {
            writeValue(value, sourceItem, promote, request)
        }
    }

    private fun writeValue(value: String, sourceItem: PasteItem, promote: Boolean, request: Long) {
        val copied = tryCopy(request, "Couldn't copy this value") {
            context.writeItemClip(sourceItem, value, request = request)
        }
        if (copied) {
            if (promote) promoteInBackground(sourceItem)
            message("Copied")
        }
    }

    fun openClipUrl(item: PasteItem, clean: Boolean) {
        scope.launch {
            val raw = hydrateText(item)?.first?.trim() ?: return@launch
            openUrl(context, if (clean) cleanTrackingUrl(raw) else raw)
        }
    }

    fun copyFencedCode(item: PasteItem) {
        val request = LastLocalCopy.beginCopy()
        scope.launch {
            val text = hydrateText(item)?.first ?: return@launch
            writeValue("```${item.codeLanguage.orEmpty()}\n$text\n```", item, promote = false, request = request)
        }
    }

    fun copyCleanUrl(item: PasteItem): Job {
        val request = LastLocalCopy.beginCopy()
        return scope.launch {
            val raw = hydrateText(item)?.first?.trim() ?: return@launch
            val cleaned = cleanTrackingUrl(raw)
            val copied = tryCopy(request, "Couldn't copy this URL") {
                context.writeItemClip(item, cleaned, request = request)
            }
            if (copied) {
                promoteInBackground(item)
                message(if (cleaned != raw) "Clean URL copied" else "URL copied")
            }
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

    fun copyOtp(item: PasteItem, burnAfterPaste: Boolean = false) {
        val otp = item.otpInfo ?: return copy(item)
        val request = LastLocalCopy.beginCopy()
        scope.launch {
            if (!isVisible(item)) return@launch
            val copied = tryCopy(request, "Couldn't copy verification code") {
                context.writeTextClip("UniSync Code", otp.normalizedCode, sensitive = true, request = request)
            }
            if (!copied) return@launch
            val burn = burnAfterPaste && item.codeCanBeBurned
            if (!burn) {
                val marked = withContext(Dispatchers.IO) { runCatching { UniSyncBridge.markOtpUsed(item.id) }.isSuccess }
                message(if (marked) "Code copied" else "Code copied. Couldn’t mark it as used.")
                return@launch
            }
            val response = withContext(Dispatchers.IO) {
                runCatching { UniSyncBridge.consumeOtp(item.id, burn) }.getOrNull()
            }
            message(codeUseMessage("copied", burn, codeWasBurned(response)))
        }
    }

    fun burnOtp(item: PasteItem) {
        scope.launch {
            if (!item.codeCanBeBurned || !isVisible(item)) return@launch
            hapticConfirm()
            val response = withContext(Dispatchers.IO) {
                runCatching { UniSyncBridge.consumeOtp(item.id, burn = true) }.getOrNull()
            }
            if (codeWasBurned(response)) {
                message("Verification code deleted")
            } else {
                hapticReject()
                message("Couldn't delete the code")
            }
        }
    }

    /** Dismisses this code only. Muting its sender is a separate choice: [muteOtpSender]. */
    fun dismissOtp(item: PasteItem) {
        hapticConfirm()
        scope.launch {
            val ok = withContext(Dispatchers.IO) {
                runCatching { UniSyncBridge.dismissOtp(item.id).optBoolean("ok", false) }.getOrDefault(false)
            }
            if (ok) {
                message("Code dismissed")
            } else {
                hapticReject()
                message("Couldn't dismiss verification code")
            }
        }
    }

    fun activateEntity(entity: DetectedEntity, sourceItem: PasteItem) {
        if (entity.actionUrl.isNullOrBlank()) return copyValue(entity.value, sourceItem, promote = true)
        val request = LastLocalCopy.beginCopy()
        whenVisible(sourceItem) {
            if (openEntityAction(context, entity)) {
                hapticConfirm()
            } else {
                writeValue(entity.value, sourceItem, promote = true, request = request)
            }
        }
    }

    fun togglePin(item: PasteItem) = pinTogether(listOf(item), !item.isPinned)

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

    /** Returns true once the new text is stored. */
    suspend fun editClip(item: PasteItem, newText: String): Boolean {
        val ok = withContext(Dispatchers.IO) {
            runCatching {
                UniSyncBridge.editText(item.id, newText).optBoolean("ok", false)
            }.getOrDefault(false)
        }
        if (ok) hapticConfirm() else hapticReject()
        message(if (ok) "Clip updated" else "Couldn't save edit")
        return ok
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

    private fun withAttachments(item: PasteItem, action: (List<LocalAttachment>) -> Unit) =
        withAttachments(listOf(item), action)

    internal fun withAttachments(items: List<PasteItem>, action: (List<LocalAttachment>) -> Unit) {
        scope.launch {
            if (items.any { !it.blobCached }) message("Downloading from your devices…")
            try {
                val files = items.flatMap { ClipboardFiles.get(context, it) }
                if (items.all { isVisible(it) }) action(files)
            } catch (e: CancellationException) {
                throw e
            } catch (_: Exception) {
                hapticReject()
                message("Couldn't get this attachment. Check that the source device is online.")
            }
        }
    }

    internal fun transferFile(transferId: String, path: String, action: FileAction) {
        val request = if (action == FileAction.COPY) LastLocalCopy.beginCopy() else null
        scope.launch {
            val file = withContext(Dispatchers.IO) {
                runCatching { receivedAttachment(context, ReceivedFiles.locate(context, transferId, path)) }.getOrNull()
            }
            if (file == null) {
                hapticReject()
                message("This file is unavailable")
            } else {
                performFileAction(listOf(file), action, request = request)
            }
        }
    }

    internal fun performFileAction(
        files: List<LocalAttachment>,
        action: FileAction,
        sourceItem: PasteItem? = null,
        request: Long? = null
    ) {
        val result = runCatching {
            when (action) {
                FileAction.OPEN -> if (files.size == 1) context.openAttachment(files.first()) else chooseFile(files, action)
                FileAction.SAVE -> chooseFile(files, action)
                FileAction.SHARE -> context.shareAttachments(files)
                FileAction.COPY -> {
                    if (!tryCopy(request, "Couldn't copy this file") { context.copyAttachments(files, request) }) return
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
            } else if (UniSyncForegroundService.isStoppedByUser(context)) {
                hapticReject()
                message(CaptureResult.SYNC_OFF.message)
            } else {
                UniSyncForegroundService.resumeIfAllowed(context)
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
