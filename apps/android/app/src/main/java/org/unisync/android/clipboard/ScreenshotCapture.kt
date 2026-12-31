package org.unisync.android.clipboard

import android.Manifest
import android.content.ClipData
import android.content.ContentUris
import android.content.Context
import android.content.pm.PackageManager
import android.database.ContentObserver
import android.net.Uri
import android.os.Build
import android.provider.MediaStore
import android.provider.MediaStore.Images.Media
import androidx.core.content.ContextCompat
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.delay
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.withTimeoutOrNull
import org.json.JSONObject
import org.unisync.android.nativebridge.UniSyncBridge
import org.unisync.android.ui.theme.UniSyncPrefs
import java.io.DataInputStream

internal val screenshotPermissions: Array<String>
    get() = when {
        Build.VERSION.SDK_INT >= 34 -> arrayOf(
            Manifest.permission.READ_MEDIA_IMAGES,
            Manifest.permission.READ_MEDIA_VISUAL_USER_SELECTED
        )
        Build.VERSION.SDK_INT >= 33 -> arrayOf(Manifest.permission.READ_MEDIA_IMAGES)
        else -> arrayOf(Manifest.permission.READ_EXTERNAL_STORAGE)
    }

internal fun canReadNewScreenshots(context: Context): Boolean =
    ContextCompat.checkSelfPermission(context, screenshotPermissions.first()) == PackageManager.PERMISSION_GRANTED

internal data class ScreenshotRow(
    val id: Long,
    val name: String,
    val folder: String,
    val addedSeconds: Long,
    val takenMs: Long,
    val size: Long,
    val generation: Long
)

internal class ScreenshotWindow(private val startedMs: Long, private val generation: Long?) {
    private val saved = mutableMapOf<Long, Long>()

    fun accepts(row: ScreenshotRow, now: Long): Boolean {
        val earliest = maxOf(startedMs, now - 60_000)
        saved.entries.removeAll { it.value < earliest / 1000 }
        if (row.id in saved || row.size !in 1..MAX_IMAGE_BYTES || row.addedSeconds !in earliest / 1000..now / 1000) return false
        if (generation != null && row.generation <= generation) return false
        if (row.takenMs > 0 && row.takenMs !in earliest..now) return false
        // Older providers only report whole seconds. Skip an ambiguous pre-opt-in row.
        if (generation == null && row.takenMs <= 0 && row.addedSeconds <= startedMs / 1000) return false
        return row.folder.equals("Screenshots", ignoreCase = true) &&
            row.name.startsWith("Screenshot", ignoreCase = true)
    }

    fun saved(row: ScreenshotRow) {
        saved[row.id] = row.addedSeconds
    }
}

internal enum class ScreenshotStatus { PAUSED, WAITING_FOR_UNLOCK, WATCHING, RETRYING }

/** SCREEN_ON can precede unlock by seconds, and some phones never deliver USER_PRESENT. */
internal suspend fun watchScreenshots(
    context: Context,
    locked: () -> Boolean = { isPhoneLocked(context) },
    status: (ScreenshotStatus) -> Unit = {},
    save: (ByteArray, String, Boolean) -> JSONObject = UniSyncBridge::captureScreenshot,
    enabled: () -> Boolean
) {
    var lockChecks = 0
    while (enabled()) {
        currentCoroutineContext().ensureActive()
        if (locked()) {
            status(ScreenshotStatus.WAITING_FOR_UNLOCK)
            delay(if (lockChecks++ < 10) 100L else 500L)
            continue
        }
        try {
            lockChecks = 0
            // Start a fresh window only after unlock. Never import from the lock screen.
            observeScreenshots(context, status, save) { enabled() && !locked() }
        } catch (e: CancellationException) {
            throw e
        } catch (_: RuntimeException) {
            // MediaStore can restart or lose access between the permission check and registration.
            status(ScreenshotStatus.RETRYING)
            delay(5_000)
        }
    }
}

private suspend fun observeScreenshots(
    context: Context,
    status: (ScreenshotStatus) -> Unit,
    save: (ByteArray, String, Boolean) -> JSONObject,
    active: () -> Boolean
) {
    val resolver = context.contentResolver
    // A preference change starts a fresh window. Never grant new permissions to an in-flight row.
    val share = UniSyncPrefs.shareScreenshots(context)
    val copy = UniSyncPrefs.copyScreenshots(context)
    val startedMs = System.currentTimeMillis()
    val generation = if (Build.VERSION.SDK_INT >= 30) runCatching {
        MediaStore.getGeneration(context, MediaStore.VOLUME_EXTERNAL_PRIMARY)
    }.getOrNull() else null
    val window = ScreenshotWindow(startedMs, generation)
    val images = if (Build.VERSION.SDK_INT >= 29) Media.getContentUri(MediaStore.VOLUME_EXTERNAL_PRIMARY)
        else Media.EXTERNAL_CONTENT_URI
    val columns = buildList {
        addAll(listOf(Media._ID, Media.DISPLAY_NAME, Media.BUCKET_DISPLAY_NAME, Media.DATE_ADDED, Media.DATE_TAKEN, Media.SIZE))
        if (generation != null) add(Media.GENERATION_ADDED)
    }.toTypedArray()
    val where = buildString {
        append("${Media.DATE_ADDED} >= ? AND ${Media.DISPLAY_NAME} LIKE 'Screenshot%'")
        if (Build.VERSION.SDK_INT >= 29) append(" AND ${Media.IS_PENDING} = 0")
        if (Build.VERSION.SDK_INT >= 30) append(" AND ${Media.IS_TRASHED} = 0")
    }
    // Recheck for up to 55 seconds, within the one-minute window for new screenshots.
    val retryDelays = longArrayOf(1_000, 2_000, 4_000, 8_000, 15_000, 25_000)
    val changes = Channel<Boolean>(Channel.CONFLATED)
    val observer = object : ContentObserver(null) {
        override fun onChange(selfChange: Boolean) { changes.trySend(true) }
    }
    try {
        changes.trySend(false) // Scan once on unlock, without scheduling retries unless media changes.
        resolver.registerContentObserver(Media.EXTERNAL_CONTENT_URI, true, observer)
        if (images != Media.EXTERNAL_CONTENT_URI) resolver.registerContentObserver(images, true, observer)
        var retry = retryDelays.size
        while (true) {
            // A provider can announce insertion while the image is pending and never announce completion.
            val wait = retryDelays.getOrNull(retry)
            val changed = if (wait == null) changes.receive() else withTimeoutOrNull(wait) { changes.receive() }
            if (changed == true) {
                retry = 0
                delay(200)
            } else if (changed == null) {
                retry++
            }
            if (!active()) return
            val now = System.currentTimeMillis()
            val since = (maxOf(startedMs, now - 60_000) / 1000).toString()
            val rows = mutableListOf<ScreenshotRow>()
            try {
                checkNotNull(resolver.query(images, columns, where, arrayOf(since), "${Media._ID} DESC")).use { cursor ->
                    while (rows.size < 64 && cursor.moveToNext()) {
                        val row = ScreenshotRow(
                            cursor.getLong(0), cursor.getString(1).orEmpty(), cursor.getString(2).orEmpty(),
                            cursor.getLong(3), cursor.getLong(4), cursor.getLong(5),
                            if (generation != null) cursor.getLong(6) else 0
                        )
                        if (window.accepts(row, now)) rows.add(row)
                    }
                }
                status(ScreenshotStatus.WATCHING)
            } catch (e: CancellationException) {
                throw e
            } catch (e: SecurityException) {
                throw e
            } catch (_: RuntimeException) {
                status(ScreenshotStatus.RETRYING)
                delay(2_000)
                // A change can arrive during backoff. Keep its delayed-publication retries.
                changes.trySend(true)
                continue
            }
            for (row in rows.asReversed()) {
                currentCoroutineContext().ensureActive()
                if (!active()) return
                val uri = ContentUris.withAppendedId(images, row.id)
                try {
                    val bytes = readScreenshot(context, uri, row.size) ?: continue
                    val mime = desktopImageMime(bytes) ?: continue
                    currentCoroutineContext().ensureActive()
                    if (!active()) return
                    val result = save(bytes, mime, share && UniSyncPrefs.shareScreenshots(context))
                    if (!result.optBoolean("ok")) continue
                    window.saved(row)
                    val id = result.optJSONObject("data")?.optString("id").orEmpty()
                    currentCoroutineContext().ensureActive()
                    if (copy && row == rows.first() && id.isNotBlank() && UniSyncPrefs.copyScreenshots(context) &&
                        active() && UniSyncBridge.visibleInWorkspace(id) &&
                        LastLocalCopy.atMs(context) <= (row.takenMs.takeIf { it > 0 } ?: row.addedSeconds * 1000)
                    ) {
                        context.writeOwnedClip(ClipData("Screenshot", arrayOf(mime), ClipData.Item(uri)))
                    }
                } catch (e: CancellationException) {
                    throw e
                } catch (_: Exception) {
                    // An image can disappear or its read grant can expire before the stream opens.
                }
            }
        }
    } finally {
        resolver.unregisterContentObserver(observer)
        changes.close()
    }
}

internal fun readScreenshot(context: Context, uri: Uri, size: Long): ByteArray? {
    if (size !in 1..MAX_IMAGE_BYTES) return null
    val stream = context.contentResolver.openInputStream(uri) ?: return null
    return DataInputStream(stream).use { input ->
        val bytes = ByteArray(size.toInt())
        input.readFully(bytes)
        bytes.takeIf { input.read() == -1 }
    }
}
