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
import java.time.LocalDateTime
import java.time.ZoneId
import java.time.format.DateTimeFormatter
import java.time.format.ResolverStyle
import java.util.Locale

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
) {
    // DATE_ADDED can lag behind the capture and even a subsequent clipboard copy.
    val captureTimeMs = takenMs.takeIf { it > 0 } ?: captureTimeFromName(name)
    fun canReplaceCopy(lastCopyMs: Long) = captureTimeMs?.let { lastCopyMs <= it } == true
}

private val screenshotName = Regex("""^Screenshot[_-](\d{8})[_-](\d{6})(?:[._-]|$)""", RegexOption.IGNORE_CASE)
private val screenshotDate = DateTimeFormatter.ofPattern("uuuuMMddHHmmss", Locale.ROOT)
    .withResolverStyle(ResolverStyle.STRICT)

// Some providers omit DATE_TAKEN. DATE_ADDED alone can describe a late lock-screen save.
private fun captureTimeFromName(name: String): Long? {
    val match = screenshotName.find(name) ?: return null
    return runCatching {
        val time = LocalDateTime.parse(match.groupValues[1] + match.groupValues[2], screenshotDate)
        val offset = ZoneId.systemDefault().rules.getValidOffsets(time).single()
        time.toInstant(offset).toEpochMilli()
    }.getOrNull()
}

internal class ScreenshotWindow(
    private val startedMs: Long,
    private val generation: Long?,
    private val registeredMs: Long = startedMs
) {
    private val saved = mutableMapOf<Long, Long>()

    fun accepts(row: ScreenshotRow, now: Long): Boolean {
        val earliest = maxOf(startedMs, now - 60_000)
        saved.entries.removeAll { it.value < earliest / 1000 }
        if (row.id in saved || row.size !in 1..MAX_IMAGE_BYTES || row.addedSeconds !in earliest / 1000..now / 1000) return false
        if (!row.folder.equals("Screenshots", ignoreCase = true) ||
            !row.name.startsWith("Screenshot", ignoreCase = true)
        ) return false
        val taken = row.captureTimeMs ?: return false
        if (taken !in earliest..now) return false
        // A screenshot can already be indexed when the worker obtains the generation baseline.
        return generation == null || row.generation > generation ||
            (taken > startedMs && taken <= registeredMs)
    }

    fun saved(row: ScreenshotRow) {
        saved[row.id] = row.addedSeconds
    }
}

internal enum class ScreenshotStatus { PAUSED, WAITING_FOR_UNLOCK, STARTING, WATCHING, RETRYING }

/** SCREEN_ON can precede unlock by seconds, and some phones never deliver USER_PRESENT. */
internal suspend fun watchScreenshots(
    context: Context,
    unlockedAt: Long? = null,
    locked: () -> Boolean = { isPhoneLocked(context) },
    status: (ScreenshotStatus) -> Unit = {},
    save: (ByteArray, String, Boolean) -> JSONObject = UniSyncBridge::captureScreenshot,
    enabled: () -> Boolean
) {
    var start = unlockedAt
    while (enabled()) {
        currentCoroutineContext().ensureActive()
        if (locked()) {
            status(ScreenshotStatus.WAITING_FOR_UNLOCK)
            start = null
            delay(100)
            continue
        }
        try {
            // A late USER_PRESENT must not reset a window already opening after a verified unlock.
            status(ScreenshotStatus.STARTING)
            val startedMs = start ?: System.currentTimeMillis()
            start = null
            observeScreenshots(context, startedMs, status, save) { enabled() && !locked() }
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
    startedMs: Long,
    status: (ScreenshotStatus) -> Unit,
    save: (ByteArray, String, Boolean) -> JSONObject,
    active: () -> Boolean
) {
    val resolver = context.contentResolver
    // A preference change starts a fresh window. Never grant new permissions to an in-flight row.
    val share = UniSyncPrefs.shareScreenshots(context)
    val copy = UniSyncPrefs.copyScreenshots(context)
    val generation = if (Build.VERSION.SDK_INT >= 30) runCatching {
        MediaStore.getGeneration(context, MediaStore.VOLUME_EXTERNAL_PRIMARY)
    }.getOrNull() else null
    val window = ScreenshotWindow(startedMs, generation, System.currentTimeMillis())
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
        changes.trySend(false) // Start with an immediate scan.
        resolver.registerContentObserver(Media.EXTERNAL_CONTENT_URI, true, observer)
        if (images != Media.EXTERNAL_CONTENT_URI) resolver.registerContentObserver(images, true, observer)
        // The first notification can precede registration while the new row is still pending.
        var retry = 0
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
            rows.sortByDescending { it.captureTimeMs }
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
                        row.canReplaceCopy(LastLocalCopy.atMs(context))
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
