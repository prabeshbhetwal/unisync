package org.unisync.android.ui.state

import androidx.compose.material3.SnackbarDuration
import androidx.compose.material3.SnackbarResult
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.unisync.android.clipboard.writeTextClip
import org.unisync.android.nativebridge.OtpConfig
import org.unisync.android.nativebridge.PasteItem
import org.unisync.android.nativebridge.UniSyncBridge

/** Preserve selection order and never publish a partial set of attachments. */
internal fun ClipActions.copyTogether(items: List<PasteItem>) {
    val single = items.singleOrNull()
    if (single != null) return copy(single)
    if (items.any { it.isAttachment }) {
        if (items.all { it.isAttachment }) withAttachments(items) { performFileAction(it, FileAction.COPY) }
        return
    }
    scope.launch {
        val parts = items.map { hydrateText(it)?.first ?: return@launch }
        val ok = parts.isNotEmpty() && runCatching {
            context.writeTextClip("UniSync", parts.joinToString("\n"), sensitive = items.any { it.isOtp })
        }.isSuccess
        if (ok) confirmFeedback() else rejectFeedback()
        message(if (ok) "Copied ${parts.size} clips" else "Couldn't copy these clips")
    }
}

internal fun ClipActions.pinTogether(
    items: List<PasteItem>,
    pinned: Boolean,
    setPinned: (String, Boolean) -> Boolean = { id, value -> UniSyncBridge.setPinned(id, value).optBoolean("ok") }
) {
    val changes = items.filter { it.isPinned != pinned }
    if (changes.isEmpty()) return
    scope.launch {
        val failed = withContext(Dispatchers.IO) {
            changes.count { !runCatching { setPinned(it.id, pinned) }.getOrDefault(false) }
        }
        if (failed == 0) {
            confirmFeedback()
        } else {
            rejectFeedback()
            val action = if (pinned) "pin" else "unpin"
            val affected = when {
                items.size == 1 -> "this clip"
                failed == 1 -> "1 clip"
                else -> "$failed clips"
            }
            message("Couldn't $action $affected")
        }
    }
}

/** Removes the clips from the feed now. Undo restores all of them for 60 s. */
internal fun ClipActions.deleteTogether(items: List<PasteItem>) {
    if (items.isEmpty()) return
    confirmFeedback()
    val undo = items.map { PendingDeletes.schedule(it.id, localOnlyDeletes) }
    scope.launch {
        snackbar.currentSnackbarData?.dismiss()
        val result = snackbar.showSnackbar(
            message = if (items.size == 1) "Clip removed" else "${items.size} clips removed",
            actionLabel = "Undo",
            duration = SnackbarDuration.Long
        )
        if (result == SnackbarResult.ActionPerformed) {
            confirmFeedback()
            undo.forEach { it() }
        }
    }
}

/** The name a code's sender is muted by, or null when the code carries none. */
internal val PasteItem.otpSender: String?
    get() = otpInfo?.run { senderLabel?.trim()?.ifEmpty { null } ?: serviceName?.trim()?.ifEmpty { null } }

/** Only the sender is muted. The app that showed the code keeps delivering codes from others. */
internal fun OtpConfig.withSenderMuted(sender: String, muted: Boolean): OtpConfig {
    val others = suppressedSenders.filterNot { it.equals(sender, ignoreCase = true) }
    return copy(suppressedSenders = if (muted) others + sender else others)
}

/** Stops later codes from this sender and dismisses this one. Settings lists muted senders. */
internal fun ClipActions.muteOtpSender(item: PasteItem) {
    val sender = item.otpSender ?: return
    suspend fun setMuted(muted: Boolean): Boolean = withContext(Dispatchers.IO) {
        runCatching {
            val config = checkNotNull(UniSyncBridge.getOtpConfig())
            UniSyncBridge.setOtpConfig(config.withSenderMuted(sender, muted)).getOrThrow()
        }.isSuccess
    }
    scope.launch {
        if (!setMuted(true)) {
            rejectFeedback()
            message("Couldn't mute $sender")
            return@launch
        }
        confirmFeedback()
        withContext(Dispatchers.IO) { runCatching { UniSyncBridge.dismissOtp(item.id) } }
        snackbar.currentSnackbarData?.dismiss()
        val result = snackbar.showSnackbar(
            message = "Codes from $sender are muted",
            actionLabel = "Unmute",
            duration = SnackbarDuration.Long
        )
        if (result == SnackbarResult.ActionPerformed) {
            message(if (setMuted(false)) "Codes from $sender will appear again" else "Couldn't unmute $sender")
        }
    }
}
