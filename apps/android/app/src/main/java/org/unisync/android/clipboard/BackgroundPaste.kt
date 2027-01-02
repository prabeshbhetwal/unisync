package org.unisync.android.clipboard

import android.app.KeyguardManager
import android.content.ClipData
import android.content.Context
import android.os.PersistableBundle
import android.os.SystemClock
import org.unisync.android.nativebridge.PasteItem
import org.unisync.android.ui.theme.UniSyncPrefs

/**
 * Android 10+ hides the clipboard from background apps, but still lets them write to it
 * (`ClipboardService`: "Writing is allowed without focus"). Without a read, UniSync cannot see a
 * copy made in another app, so an arriving clip replaces it. Settings says so, and only a clip that
 * has just been copied elsewhere may be written.
 */
internal const val BACKGROUND_PASTE_MAX_AGE_MS = 5 * 60 * 1_000L

internal const val REMOTE_CLIP_REVISION = "org.unisync.android.clipboard.REMOTE_CLIP_REVISION"
internal const val REMOTE_CLIP_LOGICAL = "org.unisync.android.clipboard.REMOTE_CLIP_LOGICAL"

/** Newest copy made on this phone that UniSync has seen, including ones it must not capture. */
internal object LastLocalCopy {
    @Volatile
    private var seenMs = 0L
    // A remote clipboard write must block an older settling screenshot, but
    // must not block the next incoming revision as if it were a local copy.
    var incomingWriteMs = 0L
        private set

    private var nextRequest = 0L
    private var lastWritten = 0L

    @Synchronized
    fun beginCopy(): Long = ++nextRequest

    // A later tap supersedes pending work only once its clipboard write succeeds.
    @Synchronized
    fun writeIfCurrent(request: Long?, write: () -> Unit): Boolean {
        if (request != null && request <= lastWritten) return false
        write()
        lastWritten = maxOf(lastWritten, request ?: beginCopy())
        return true
    }

    @Synchronized
    fun noteIncomingWrite() {
        incomingWriteMs = System.currentTimeMillis()
        lastWritten = beginCopy()
    }

    @Synchronized
    fun note(ms: Long) {
        if (ms > seenMs) seenMs = ms
    }

    fun atMs(context: Context): Long =
        maxOf(seenMs, UniSyncPrefs.lastCapturedTimestamp(context), UniSyncPrefs.lastObservedZeroTsMs(context))

    fun resetForTesting() {
        seenMs = 0L
        incomingWriteMs = 0L
    }
}

/** Returns false when a newer copy that UniSync saw being made on this phone was kept instead. */
internal fun Context.pasteIncomingWithoutReading(item: PasteItem, revision: Long): Boolean {
    if (!item.canPasteAsText || item.isOtp || revision <= LastLocalCopy.atMs(this)) return false
    writeRemoteClip(item, revision)
    return true
}

internal fun Context.writeRemoteClip(item: PasteItem, revision: Long) {
    val label = "UniSync (${item.originDeviceName})"
    val clip = if (item.clipboardHtml == null) ClipData.newPlainText(label, item.previewText)
    else ClipData.newHtmlText(label, item.previewText, item.clipboardHtml)
    clip.description.extras = PersistableBundle().apply {
        putBoolean(OWN_CLIP_EXTRA, true)
        putLong(REMOTE_CLIP_REVISION, revision)
        putLong(REMOTE_CLIP_LOGICAL, item.copiedLogical)
    }
    RecentClipboardWrites.remember(this, clip)
    synchronized(LastLocalCopy) {
        clipboardManager(this).setPrimaryClip(clip)
        LastLocalCopy.noteIncomingWrite()
    }
}

/**
 * Settles an arrival while UniSync can't inspect the clipboard: writes it, or announces it when the
 * user has turned automatic writes off or Android refuses the write. Returns false to keep it queued
 * until UniSync can look again.
 */
internal fun Context.settleIncomingInBackground(
    entry: PendingRemotePaste,
    item: PasteItem,
    appInFocus: Boolean
): Boolean {
    if (!UniSyncPrefs.pasteIncomingClips(this)) {
        if (!appInFocus) IncomingClipNotification.post(this, item)
        return true
    }
    if (isPhoneLocked(this)) return false
    if (SystemClock.elapsedRealtime() > entry.backgroundPasteDeadlineElapsedMs) {
        if (!appInFocus && !entry.staleAlertPosted) {
            IncomingClipNotification.post(this, item)
            entry.staleAlertPosted = true
        }
        return false
    }
    val written = runCatching { pasteIncomingWithoutReading(item, entry.revision) }
    if (written.isFailure && !appInFocus) IncomingClipNotification.post(this, item)
    if (written.getOrDefault(false)) IncomingClipNotification.cancel(this)
    return written.isSuccess
}

internal fun isPhoneLocked(context: Context): Boolean {
    val keyguard = context.getSystemService(KeyguardManager::class.java) ?: return true
    return keyguard.isDeviceLocked || keyguard.isKeyguardLocked
}
