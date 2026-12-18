package org.unisync.android.shizuku

import android.content.ClipData
import android.content.Context
import android.os.ParcelFileDescriptor
import android.os.SystemClock
import android.system.Os
import android.system.OsConstants
import android.system.StructPollfd
import java.io.File
import java.io.InputStream
import java.security.MessageDigest
import org.unisync.android.clipboard.CapturePayload
import org.unisync.android.clipboard.CaptureResult
import org.unisync.android.clipboard.ClipboardCapture
import org.unisync.android.clipboard.LocalAttachment
import org.unisync.android.clipboard.MAX_IMAGE_BYTES
import org.unisync.android.clipboard.RecentClipboardWrites
import org.unisync.android.clipboard.capturePayload
import org.unisync.android.clipboard.desktopImageMimeForFile
import org.unisync.android.clipboard.fileProviderAuthority
import org.unisync.android.shizuku.bridge.isBlocked

/** Only the bridge's sanitized text or one already-open image is accepted. Never resolve its URI here. */
internal fun bridgePayload(context: Context, clip: ClipData, hasDescriptor: Boolean, timestamp: Long = 0L): CapturePayload? {
    if (clip.itemCount != 1 || clip.description.isBlocked()) return null
    val item = clip.getItemAt(0)
    if (item.intent != null) return null
    if (hasDescriptor) {
        val uri = item.uri ?: return null
        if (uri.scheme != "content" || uri.authority.isNullOrBlank() || '@' in uri.authority.orEmpty() ||
            uri.authority == fileProviderAuthority(context)
        ) return null
    } else if (item.uri != null || item.text.isNullOrBlank() || RecentClipboardWrites.matches(item.text.toString())) {
        return null
    }
    return capturePayload(clip, timestamp = timestamp)
}

/** The caller owns the descriptor and closes it even when the queued event is dropped. */
internal suspend fun captureBridgeClip(
    context: Context,
    clip: ClipData,
    image: ParcelFileDescriptor?,
    timestamp: Long = 0L,
    allowed: () -> Boolean
): CaptureResult {
    if (!allowed()) return CaptureResult.PAUSED
    val payload = bridgePayload(context, clip, image != null, timestamp) ?: return CaptureResult.SKIPPED
    if (image == null) return ClipboardCapture.capture(context, payload, "Android", allowed)
    val size = image.statSize
    if (size > MAX_IMAGE_BYTES) return CaptureResult.UNREADABLE

    val file = File.createTempFile("shizuku-", ".image", context.cacheDir)
    try {
        // A provider may return a pipe and stall. Bound the wait as well as the bytes.
        val poll = arrayOf(StructPollfd().apply {
            fd = image.fileDescriptor
            events = OsConstants.POLLIN.toShort()
        })
        val deadline = SystemClock.elapsedRealtime() + 15_000
        val hash = ParcelFileDescriptor.AutoCloseInputStream(image).use { stream ->
            stageBridgeImage(stream, file) {
                val remaining = (deadline - SystemClock.elapsedRealtime()).toInt()
                allowed() && remaining > 0 && (size >= 0L || Os.poll(poll, remaining) > 0 && allowed())
            }
        } ?: return CaptureResult.UNREADABLE
        if (size >= 0L && file.length() != size) return CaptureResult.UNREADABLE
        val mime = desktopImageMimeForFile(file) ?: return CaptureResult.UNREADABLE
        if (!allowed()) return CaptureResult.PAUSED
        return ClipboardCapture.importPayload(
            context, payload, "Android", LocalAttachment(file, mime), hash.takeIf { payload.timestamp == 0L }, allowed
        )
    } finally {
        file.delete()
    }
}

internal fun stageBridgeImage(input: InputStream, file: File, canRead: () -> Boolean): String? {
    val digest = MessageDigest.getInstance("SHA-256")
    val buffer = ByteArray(64 * 1024)
    var count = 0L
    file.outputStream().use { output ->
        while (true) {
            if (!canRead()) return null
            val n = input.read(buffer)
            if (n < 0) break
            count += n
            if (n == 0 || count > MAX_IMAGE_BYTES) return null
            digest.update(buffer, 0, n)
            output.write(buffer, 0, n)
        }
    }
    return digest.digest().joinToString("") { "%02x".format(it) }
}
