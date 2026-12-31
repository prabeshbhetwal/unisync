package org.unisync.android.clipboard

import android.Manifest
import android.content.ClipData
import android.content.ContentUris
import android.content.Context
import android.content.pm.PackageManager
import android.database.ContentObserver
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.net.Uri
import android.os.Build
import android.os.SystemClock
import android.provider.MediaStore
import android.provider.MediaStore.Images.Media
import androidx.core.content.ContextCompat
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.delay
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.isActive
import kotlinx.coroutines.withTimeoutOrNull
import org.unisync.android.nativebridge.UniSyncBridge
import org.unisync.android.ui.theme.UniSyncPrefs
import java.io.ByteArrayOutputStream
import java.io.File
import java.io.InputStream
import java.io.OutputStream
import java.io.RandomAccessFile
import java.lang.OutOfMemoryError
import java.security.MessageDigest
import java.time.LocalDateTime
import java.time.ZoneId
import java.time.format.DateTimeFormatter
import java.time.format.ResolverStyle
import java.util.Locale
import java.util.function.LongSupplier

// Match the native file importer. Only images up to MAX_IMAGE_BYTES cross JNI as a byte array.
internal const val MAX_SCREENSHOT_BYTES = 64L * 1024 * 1024
private const val CAPTURE_WINDOW_MS = 180_000L
private const val IDLE_SCAN_MS = 30_000L
private const val MIN_SCAN_MS = 32L
private const val SETTLE_MS = 64L
private const val FIRST_RETRY_MS = 150L
// A tracked row gets enough time for its last scheduled read and one stable re-read.
private const val FINAL_READ_GRACE_MS = SETTLE_MS + 4_000L
private const val FIRST_PROBE_MS = 2_000L
private const val SCAN_ROWS = 64
private const val TRACKED_ROWS = 256
private const val READS_PER_SCAN = 4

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

/** A later photo grant must not silently re-enable copying or automatic sharing. */
internal fun clearRevokedScreenshotAccess(context: Context) {
    if (UniSyncPrefs.screenshots(context) && !canReadNewScreenshots(context)) {
        UniSyncPrefs.prefs(context).edit()
            .putBoolean(UniSyncPrefs.KEY_SCREENSHOTS, false)
            .putBoolean(UniSyncPrefs.KEY_COPY_SCREENSHOTS, false)
            .putBoolean(UniSyncPrefs.KEY_SHARE_SCREENSHOTS, false)
            .apply()
    }
}

internal data class ScreenshotRow(
    val id: Long,
    val name: String,
    val folder: String,
    val addedSeconds: Long,
    val takenMs: Long,
    val size: Long,
    val generation: Long,
    val modifiedGeneration: Long = 0L,
    val modifiedSeconds: Long = 0L,
    val pending: Boolean = false
) {
    // Use insertion time only to track a pending row until its capture time is known.
    val captureMs: Long = takenMs.takeIf { it > 0 } ?:
        (if (pending) addedSeconds * 1000 else captureTimeFromName(name) ?: 0L)
    val ready: Boolean get() = !pending && size in 1..MAX_SCREENSHOT_BYTES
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

/** Retained only across screen locks while the same capture consent is active. */
internal class ScreenshotSession {
    private var version: String? = null
    private var last: ScreenshotWindow? = null
    private var resuming = false

    @Synchronized
    fun lock() { resuming = true }

    @Synchronized
    fun open(startedMs: Long, generation: Long?, registeredMs: Long, version: String?): ScreenshotWindow {
        val previous = when {
            !resuming || version.isNullOrBlank() || generation == null || generation < 0 -> null
            last == null -> generation
            version == this.version -> last?.latestGeneration?.takeIf { it in 0..generation }
            else -> null
        }
        resuming = false
        this.version = version
        return ScreenshotWindow(startedMs, generation, registeredMs, previous).also { last = it }
    }
}

internal class ScreenshotWindow(
    private val startedMs: Long,
    private val generation: Long?,
    private val registeredMs: Long = startedMs,
    private val previousGeneration: Long? = null
) {
    var latestGeneration = generation
        private set

    fun noteInsertion(row: ScreenshotRow) {
        latestGeneration = latestGeneration?.let { maxOf(it, row.generation) }
    }

    fun earliest(now: Long, tracked: Boolean = false): Long =
        maxOf(startedMs, now - CAPTURE_WINDOW_MS - if (tracked) FINAL_READ_GRACE_MS else 0L)

    // A rounded capture time can also describe a delayed lock-screen save. Never sync it.
    fun localAtUnlock(row: ScreenshotRow): Boolean =
        previousGeneration != null && row.generation > previousGeneration &&
            row.captureMs < startedMs && row.captureMs == startedMs / 1000 * 1000 &&
            (!row.pending || row.takenMs > 0)

    fun contains(row: ScreenshotRow, now: Long, tracked: Boolean = false): Boolean {
        val earliest = earliest(now, tracked)
        if (row.addedSeconds !in earliest / 1000..now / 1000) return false
        if (!row.folder.equals("Screenshots", ignoreCase = true) ||
            !row.name.startsWith("Screenshot", ignoreCase = true)
        ) return false
        if (previousGeneration != null && row.generation in 1..previousGeneration) return false
        if (localAtUnlock(row)) return earliest == startedMs && now >= startedMs
        // A new image may already be indexed by the time the generation baseline is read.
        // An old insertion with only a newer modification must stay out.
        if (!tracked && generation != null && row.generation in 1..generation &&
            !(row.captureMs > startedMs && row.captureMs <= registeredMs)
        ) return false
        return row.captureMs in earliest..now
    }

    fun accepts(row: ScreenshotRow, now: Long, tracked: Boolean = false): Boolean =
        row.ready && contains(row, now, tracked)
}

/** Coalesce wake-ups, but retain every changed row across a scan or a burst of notifications. */
internal class ScreenshotChanges {
    private val rows = linkedSetOf<Long>()

    @Synchronized
    fun add(id: Long) {
        rows.add(id)
        if (rows.size > TRACKED_ROWS) rows.remove(rows.first())
    }

    @Synchronized
    fun drain(): Set<Long> = rows.toSet().also { rows.clear() }
}

internal enum class ScreenshotStatus { PAUSED, WAITING_FOR_UNLOCK, STARTING, WATCHING, RETRYING }

/** SCREEN_ON can precede unlock by seconds, and some phones never deliver USER_PRESENT. */
internal suspend fun watchScreenshots(
    context: Context,
    unlockedAt: Long? = null,
    session: ScreenshotSession = ScreenshotSession(),
    locked: () -> Boolean = { isPhoneLocked(context) },
    status: (ScreenshotStatus) -> Unit = {},
    save: (ByteArray, String, Boolean, String?, LongSupplier) -> String? = ::saveScreenshot,
    enabled: () -> Boolean
) {
    var start = unlockedAt
    while (enabled()) {
        currentCoroutineContext().ensureActive()
        if (locked()) {
            session.lock()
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
            observeScreenshots(context, startedMs, session, status, save) { enabled() && !locked() }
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
    session: ScreenshotSession,
    status: (ScreenshotStatus) -> Unit,
    save: (ByteArray, String, Boolean, String?, LongSupplier) -> String?,
    active: () -> Boolean
) {
    val resolver = context.contentResolver
    // A preference change starts a fresh window. Never grant new permissions to an in-flight row.
    val share = UniSyncPrefs.shareScreenshots(context)
    val copy = UniSyncPrefs.copyScreenshots(context)
    val generation = if (Build.VERSION.SDK_INT >= 30) runCatching {
        MediaStore.getGeneration(context, MediaStore.VOLUME_EXTERNAL_PRIMARY)
    }.getOrNull() else null
    val version = if (Build.VERSION.SDK_INT >= 30 && generation != null) runCatching {
        MediaStore.getVersion(context, MediaStore.VOLUME_EXTERNAL_PRIMARY)
    }.getOrNull() else null
    currentCoroutineContext().ensureActive()
    if (!active()) return
    val window = session.open(startedMs, generation, System.currentTimeMillis(), version)
    // The service serializes watchers. Remove an interrupted import after process death.
    screenshotStage(context).listFiles()?.filter { it.isFile }?.forEach { it.delete() }
    val watcher = ScreenshotWatcher(context, window, copy, share, save = save, status = status)
    val eligible = {
        active() && share == UniSyncPrefs.shareScreenshots(context) && copy == UniSyncPrefs.copyScreenshots(context)
    }
    val changes = Channel<Unit>(Channel.CONFLATED)
    val pending = ScreenshotChanges()
    val observer = object : ContentObserver(null) {
        override fun onChange(selfChange: Boolean) = onChange(selfChange, null)
        override fun onChange(selfChange: Boolean, uri: Uri?) {
            pending.add(uri?.lastPathSegment?.toLongOrNull() ?: 0L)
            changes.trySend(Unit)
        }
    }
    var registered = false
    try {
        if (!eligible()) return
        // Some providers only expose one collection for notifications. The bounded
        // rescan still works if neither collection supports an observer.
        for (collection in setOf(Media.EXTERNAL_CONTENT_URI, watcher.images)) {
            try {
                resolver.registerContentObserver(collection, true, observer)
                registered = true
            } catch (_: IllegalArgumentException) {
                continue
            } catch (e: SecurityException) {
                if (!eligible()) throw e
            }
        }
        var rescanMs = FIRST_RETRY_MS
        while (eligible()) {
            val scanStarted = SystemClock.elapsedRealtime()
            val wait = watcher.scan(pending.drain(), eligible)
            if (!eligible()) break
            // Insertion can notify before publication. Back off on silence, throttle only bursts.
            val notified = withTimeoutOrNull(minOf(wait, rescanMs)) { changes.receive() }
            if (notified != null) {
                rescanMs = FIRST_RETRY_MS
                delay(MIN_SCAN_MS - (SystemClock.elapsedRealtime() - scanStarted))
            } else {
                rescanMs = minOf(rescanMs * 2, IDLE_SCAN_MS)
            }
        }
    } finally {
        changes.close()
        if (registered) runCatching { resolver.unregisterContentObserver(observer) }
        clearRevokedScreenshotAccess(context)
    }
}

private fun saveScreenshot(
    bytes: ByteArray, mime: String, share: Boolean, previous: String?, historyAtMs: LongSupplier
): String? {
    val result = UniSyncBridge.captureScreenshot(bytes, mime, share, previous, historyAtMs)
    return if (result.optBoolean("ok")) result.optJSONObject("data")?.optString("id").orEmpty() else null
}

private fun screenshotStage(context: Context) = File(context.cacheDir, "screenshot-import")

private fun saveLargeScreenshot(
    file: File, mime: String, share: Boolean, thumbnail: ByteArray?, previous: String?, historyAtMs: LongSupplier
): String? {
    val result = UniSyncBridge.captureScreenshotFile(file.absolutePath, mime, share, thumbnail, previous, historyAtMs)
    return if (result.optBoolean("ok")) result.optJSONObject("data")?.optString("id").orEmpty() else null
}

internal class ScreenshotWatcher(
    private val context: Context,
    private val window: ScreenshotWindow,
    private val copy: Boolean,
    private val share: Boolean,
    private val save: (ByteArray, String, Boolean, String?, LongSupplier) -> String? = ::saveScreenshot,
    private val saveLarge: (File, String, Boolean, ByteArray?, String?, LongSupplier) -> String? = ::saveLargeScreenshot,
    private val preview: (File) -> ByteArray? = ::screenshotPreview,
    private val visible: (String) -> Boolean = UniSyncBridge::visibleInWorkspace,
    private val wallClock: () -> Long = System::currentTimeMillis,
    private val elapsedClock: () -> Long = SystemClock::elapsedRealtime,
    private val status: (ScreenshotStatus) -> Unit = {}
) {
    private class Candidate(first: ScreenshotRow, private val firstSeenMs: Long) {
        var original = first
            private set
        var row = first
            private set
        var nextReadAt = 0L
        var probeDelay = FIRST_RETRY_MS
        var observed: ScreenshotProbe? = null
        var saved: ByteArray? = null
        var savedId: String? = null
        var incomplete: ByteArray? = null
        var localOnly = false

        // A provider may reuse a numeric ID for a different insertion. Older
        // versions have no generation, so require the same name and creation second.
        fun sameInsertion(next: ScreenshotRow): Boolean =
            if (original.generation > 0) original.generation == next.generation
            else next.generation == 0L && original.addedSeconds == next.addedSeconds && original.name == next.name

        fun update(next: ScreenshotRow) {
            if (row == next) return
            // Replace the pending insertion time with the first verified capture time, even if
            // it is earlier. A later scrolling edit cannot move the capture past a newer copy.
            if (original.pending && original.takenMs <= 0 && (!next.pending || next.takenMs in 1..firstSeenMs)) {
                original = if (next.captureMs <= firstSeenMs) next else next.copy(takenMs = original.captureMs)
            }
            row = next
            reset()
        }

        fun reset() {
            observed = null
            nextReadAt = 0L
            probeDelay = FIRST_RETRY_MS
        }

        fun probeLater(now: Long) {
            observed = null
            nextReadAt = now + probeDelay
            probeDelay = (probeDelay * 2).coerceAtMost(IDLE_SCAN_MS)
        }
    }

    private val resolver = context.contentResolver
    val images = if (Build.VERSION.SDK_INT >= 29) Media.getContentUri(MediaStore.VOLUME_EXTERNAL_PRIMARY)
        else Media.EXTERNAL_CONTENT_URI
    private val columns = buildList {
        addAll(listOf(Media._ID, Media.DISPLAY_NAME, Media.BUCKET_DISPLAY_NAME, Media.DATE_ADDED,
            Media.DATE_TAKEN, Media.SIZE, Media.DATE_MODIFIED))
        if (Build.VERSION.SDK_INT >= 30) addAll(listOf(Media.GENERATION_ADDED, Media.GENERATION_MODIFIED))
        if (Build.VERSION.SDK_INT >= 29) add(Media.IS_PENDING)
    }.toTypedArray()
    private val where = buildString {
        append("${Media.DATE_ADDED} BETWEEN ? AND ? AND ${Media.DISPLAY_NAME} LIKE 'Screenshot%'")
        if (Build.VERSION.SDK_INT >= 30) append(" AND ${Media.IS_TRASHED} = 0")
    }
    private val tracked = LinkedHashMap<Long, Candidate>(16, 0.75f, true)
    private val captureOrder = compareBy<Candidate>({ it.original.captureMs }, { it.original.generation }, { it.original.id })
    private var newest: Candidate? = null
    private var ownCopyMs = 0L

    private fun query(now: Long, id: Long? = null): List<ScreenshotRow>? {
        val args = arrayOf((window.earliest(now, tracked = true) / 1000).toString(), (now / 1000).toString())
        val rows = resolver.query(
            images, columns, if (id == null) where else "$where AND ${Media._ID} = ?",
            if (id == null) args else args + id.toString(), "${Media._ID} DESC"
        )?.use { cursor ->
            val addedGeneration = cursor.getColumnIndex(Media.GENERATION_ADDED)
            val modifiedGeneration = cursor.getColumnIndex(Media.GENERATION_MODIFIED)
            val pending = cursor.getColumnIndex(Media.IS_PENDING)
            buildList {
                while (size < SCAN_ROWS && cursor.moveToNext()) {
                    add(ScreenshotRow(
                        cursor.getLong(0), cursor.getString(1).orEmpty(), cursor.getString(2).orEmpty(),
                        cursor.getLong(3), cursor.getLong(4), cursor.getLong(5),
                        if (addedGeneration >= 0) cursor.getLong(addedGeneration) else 0L,
                        if (modifiedGeneration >= 0) cursor.getLong(modifiedGeneration) else 0L,
                        cursor.getLong(6), pending >= 0 && cursor.getInt(pending) != 0
                    ))
                }
            }
        }
        rows?.forEach(window::noteInsertion)
        return rows?.filter {
            (id == null || it.id == id) && window.contains(it, now, tracked[it.id]?.sameInsertion(it) == true)
        }
    }

    suspend fun scan(changedIds: Set<Long> = emptySet(), active: () -> Boolean): Long {
        currentCoroutineContext().ensureActive()
        if (!active()) return IDLE_SCAN_MS
        val now = wallClock()
        val rows = try {
            checkNotNull(query(now))
        } catch (e: CancellationException) {
            throw e
        } catch (e: SecurityException) {
            throw e
        } catch (_: RuntimeException) {
            status(ScreenshotStatus.RETRYING)
            return 2_000L
        }
        status(ScreenshotStatus.WATCHING)
        val earliestSeconds = window.earliest(now, tracked = true) / 1000
        tracked.entries.removeAll { it.value.row.addedSeconds < earliestSeconds }
        val present = rows.map { row ->
            val prior = tracked[row.id]
            val candidate = if (prior != null && prior.sameInsertion(row)) {
                prior.apply { update(row) }
            } else {
                Candidate(row, now).also { tracked[row.id] = it }
            }
            // Scrolling can rewrite the date. A later edit must never grant permission to share.
            if (window.localAtUnlock(row)) candidate.localOnly = true
            candidate
        }
        // A late insertion without a capture time must not block a completed screenshot.
        val timed = present.asSequence().filterNot { it.localOnly || (it.original.pending && it.original.takenMs <= 0) }
        timed.maxWithOrNull(captureOrder)?.let { candidate ->
            val previous = newest
            if (previous == null || captureOrder.compare(candidate, previous) >= 0) newest = candidate
        }
        val ready = present.filter { it.row.ready }
        // An OEM may update the bytes without touching any MediaStore column.
        // A collection-wide notification is a hint for the most recent shot.
        for (candidate in ready) {
            if (candidate.observed != null) continue
            if (candidate.row.id in changedIds || (0L in changedIds && candidate === newest)) {
                candidate.reset()
            }
        }
        val readyIds = ready.mapTo(mutableSetOf()) { it.row.id }
        for ((id, candidate) in tracked) {
            if (id !in readyIds) candidate.reset()
        }
        val oldest = tracked.entries.iterator()
        while (tracked.size > TRACKED_ROWS) {
            oldest.next()
            oldest.remove()
        }
        val due = ready.sortedWith(compareBy<Candidate> { it.nextReadAt }.thenBy { it.row.captureMs }.thenBy { it.row.id })
        for (candidate in due.take(READS_PER_SCAN)) {
            if (candidate.nextReadAt > elapsedClock()) break
            currentCoroutineContext().ensureActive()
            if (!active()) return IDLE_SCAN_MS
            try {
                capture(candidate, active)
            } catch (e: CancellationException) {
                throw e
            } catch (e: SecurityException) {
                if (!active()) throw e
                candidate.probeLater(elapsedClock())
            } catch (_: Exception) {
                // MediaStore metadata may lead or lag the underlying file during a write.
                candidate.probeLater(elapsedClock())
            }
        }
        val elapsed = elapsedClock()
        val afterScan = wallClock()
        val nextReadAt = ready.minOfOrNull { candidate ->
            // Reserve one last probe at the deadline even if backoff would skip past it.
            val remaining = candidate.original.captureMs + CAPTURE_WINDOW_MS - afterScan
            if (candidate.observed == null && remaining > 0) {
                candidate.nextReadAt = minOf(candidate.nextReadAt, elapsed + remaining)
            }
            candidate.nextReadAt
        } ?: return IDLE_SCAN_MS
        return (nextReadAt - elapsed).coerceIn(MIN_SCAN_MS, IDLE_SCAN_MS)
    }

    private fun isCurrent(candidate: Candidate): Boolean = synchronized(LastLocalCopy) {
        val lastCopy = LastLocalCopy.atMs(context)
        // A screenshot taken during the previous one's settle period can precede our own write.
        // Never round a whole-second EXIF time forward over a more precise clipboard write.
        val cutoff = candidate.original.captureMs
        !candidate.localOnly && candidate === newest && LastLocalCopy.incomingWriteMs <= cutoff &&
            (lastCopy <= cutoff || lastCopy == ownCopyMs)
    }

    private suspend fun capture(candidate: Candidate, active: () -> Boolean) {
        val row = candidate.row
        if (!window.accepts(row, wallClock(), tracked = true)) {
            candidate.probeLater(elapsedClock())
            return
        }
        val uri = ContentUris.withAppendedId(images, row.id)
        val observed = candidate.observed
        if (observed == null) {
            // Even when metadata stays unchanged, a scroll capture can replace the
            // contents. Stream probes through a small buffer rather than allocating
            // a full-size image for every previously imported row on each scan.
            val probe = probeScreenshot(context, uri)
            if (probe == null || candidate.saved?.contentEquals(probe.digest) == true ||
                candidate.incomplete?.contentEquals(probe.digest) == true
            ) {
                candidate.probeLater(elapsedClock())
            } else {
                candidate.probeDelay = FIRST_RETRY_MS
                candidate.observed = probe
                candidate.nextReadAt = elapsedClock() + SETTLE_MS
            }
            return
        }
        // Large scroll captures go straight to an app-private temporary file.
        // No full-size JVM byte array or decoded bitmap is needed for those images.
        val stage = if (observed.size > MAX_IMAGE_BYTES) {
            val dir = screenshotStage(context).apply { mkdirs() }
            File.createTempFile("capture-", ".tmp", dir)
        } else null
        val mime: String
        val id: String?
        try {
            val bytes = if (stage == null) readStableScreenshot(context, uri, observed) else null
            val type = if (stage != null) {
                val written = stage.outputStream().use { probeScreenshot(context, uri, it) }
                if (written?.size != observed.size || !written.digest.contentEquals(observed.digest)) {
                    candidate.reset()
                    return
                }
                completeFileMime(stage)
            } else bytes?.let { completeScreenshotMime(it) }
            if (type == null) {
                if (stage != null || bytes != null) candidate.incomplete = observed.digest
                candidate.reset()
                return
            }
            mime = type
            currentCoroutineContext().ensureActive()
            if (!active()) return
            val thumb = try {
                stage?.let(preview)
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (_: Exception) {
                // A vendor bitmap decoder may reject an otherwise complete image.
                null
            } catch (_: OutOfMemoryError) {
                // The optional bitmap must not prevent importing the staged original.
                null
            }
            // A provider can replace or mark the row pending while the stream is open.
            if (query(wallClock(), row.id)?.firstOrNull() != row) {
                candidate.probeLater(elapsedClock())
                return
            }
            currentCoroutineContext().ensureActive()
            if (!active() || !window.accepts(row, wallClock(), tracked = true)) return
            // Native code consults this once, after copying and hashing the blob. A newer
            // paste during I/O makes this history-only. Revoked access cancels the save.
            val coroutine = currentCoroutineContext()
            val historyAtMs = LongSupplier {
                when {
                    !coroutine.isActive || !active() -> -1L
                    isCurrent(candidate) -> 0L
                    else -> candidate.original.captureMs
                }
            }
            val mayShare = share && !candidate.localOnly
            id = if (stage != null) saveLarge(stage, mime, mayShare, thumb, candidate.savedId, historyAtMs)
                else save(checkNotNull(bytes), mime, mayShare, candidate.savedId, historyAtMs)
        } finally {
            stage?.delete()
        }
        if (id != null) {
            candidate.saved = observed.digest
            candidate.probeDelay = FIRST_PROBE_MS
            // A suppressed duplicate has no new ID. Never retire an unrelated clip.
            if (id.isNotBlank()) candidate.savedId = id
        }
        candidate.probeLater(elapsedClock())

        currentCoroutineContext().ensureActive()
        // Some keyboards cache the old bitmap even if the URI stays the same.
        if (!copy || candidate !== newest || id.isNullOrBlank() || !active() || !visible(id)) return
        synchronized(LastLocalCopy) {
            if (isCurrent(candidate) && active() && window.accepts(row, wallClock(), tracked = true)) {
                context.writeOwnedClip(ClipData("Screenshot", arrayOf(mime), ClipData.Item(uri)))
                ownCopyMs = LastLocalCopy.atMs(context)
            }
        }
    }
}

private data class ScreenshotProbe(val size: Int, val digest: ByteArray)

private suspend fun probeScreenshot(
    context: Context, uri: Uri, output: OutputStream? = null
): ScreenshotProbe? {
    val coroutine = currentCoroutineContext()
    val digest = MessageDigest.getInstance("SHA-256")
    val buffer = ByteArray(64 * 1024)
    var count = 0
    context.contentResolver.openInputStream(uri)?.use { input ->
        while (true) {
            coroutine.ensureActive()
            val read = input.read(buffer)
            if (read < 0) break
            if (read == 0 || count + read > MAX_SCREENSHOT_BYTES) return null
            output?.write(buffer, 0, read)
            digest.update(buffer, 0, read)
            count += read
        }
    } ?: return null
    return if (count == 0) null else ScreenshotProbe(count, digest.digest())
}

private suspend fun readStableScreenshot(context: Context, uri: Uri, probe: ScreenshotProbe): ByteArray? {
    val coroutine = currentCoroutineContext()
    // Use the probed length. MediaStore can lag behind both file growth and
    // recompression, and accepting a prefix would truncate a scrolling image.
    val bytes = ByteArray(probe.size)
    context.contentResolver.openInputStream(uri)?.use { input ->
        var count = 0
        while (count < bytes.size) {
            coroutine.ensureActive()
            val read = input.read(bytes, count, minOf(256 * 1024, bytes.size - count))
            if (read <= 0) return null
            count += read
        }
        if (input.read() != -1) return null
    } ?: return null
    return bytes.takeIf { MessageDigest.getInstance("SHA-256").digest(it).contentEquals(probe.digest) }
}

private fun completeFileMime(file: File): String? = RandomAccessFile(file, "r").use { source ->
    val header = ByteArray(16).also(source::readFully)
    source.seek(source.length() - 8)
    val tail = ByteArray(8).also(source::readFully)
    completeScreenshotMime(header, tail, source.length().toInt()) { file.inputStream() }
}

private fun completeScreenshotMime(
    header: ByteArray, bytes: ByteArray = header, size: Int = bytes.size,
    openJpeg: () -> InputStream = { header.inputStream() }
): String? {
    // Some Android vendors use WebP. The RIFF length excludes the first eight bytes.
    if (header.size >= 16 && header.decodeToString(0, 4) == "RIFF" && header.decodeToString(8, 12) == "WEBP") {
        val length = (0..3).sumOf { (header[4 + it].toLong() and 255) shl (it * 8) }
        return "image/webp".takeIf { length + 8 == size.toLong() }
    }
    val mime = desktopImageMime(header) ?: return null
    // A screenshot writer can pause with a valid header but no end marker.
    // Samsung may append extra metadata after JPEG's end-of-image marker.
    return when (mime) {
        "image/jpeg" -> mime.takeIf { openJpeg().use(::hasJpegEnd) }
        "image/png" -> mime.takeIf {
            size >= 20 && bytes.copyOfRange(bytes.size - 8, bytes.size)
                .contentEquals(byteArrayOf(73, 69, 78, 68, -82, 66, 96, -126))
        }
        else -> mime
    }
}

/** Follow the outer JPEG markers. Metadata and thumbnails can contain their own FF D9. */
private fun hasJpegEnd(input: InputStream): Boolean {
    val buffer = ByteArray(64 * 1024)
    var offset = 0
    var count = 0
    fun next(): Int {
        if (offset >= count) {
            count = input.read(buffer)
            if (count <= 0) return -1
            offset = 0
        }
        return buffer[offset++].toInt() and 255
    }
    if (next() != 0xff || next() != 0xd8) return false
    var inScan = false
    var sawScan = false
    while (true) {
        // Skip compressed data in memory, including on the staged large-file path.
        if (inScan) while (offset < count && buffer[offset] != (-1).toByte()) offset++
        val prefix = next()
        if (prefix < 0) return false
        if (prefix != 0xff) {
            if (!inScan) return false
            continue
        }
        var marker = next()
        while (marker == 0xff) marker = next() // fill bytes
        when (marker) {
            -1, 0xd8 -> return false
            0xd9 -> return sawScan // vendor metadata may follow the image
            0x01 -> continue
            0x00, in 0xd0..0xd7 -> { // stuffed FF or restart marker
                if (!inScan) return false
                continue
            }
        }
        val high = next()
        val low = next()
        if (high < 0 || low < 0) return false
        val length = (high shl 8) or low
        if (length < 2) return false
        repeat(length - 2) { if (next() < 0) return false }
        inScan = marker == 0xda || (inScan && marker == 0xdc) // start of scan or define number of lines
        if (inScan) sawScan = true
    }
}

/** Oversize originals cannot use the byte-array preview API. Keep a small, bounded inline preview. */
internal fun screenshotPreview(file: File): ByteArray? {
    val opts = BitmapFactory.Options().apply { inJustDecodeBounds = true }
    BitmapFactory.decodeFile(file.path, opts)
    if (opts.outWidth <= 0 || opts.outHeight <= 0) return null
    opts.inJustDecodeBounds = false
    opts.inSampleSize = previewSampleSize(opts.outWidth, opts.outHeight, 1440, 4096)
    var sampled = BitmapFactory.decodeFile(file.path, opts) ?: return null
    try {
        val output = ByteArrayOutputStream()
        while (true) {
            for (quality in listOf(85, 60, 35)) {
                output.reset()
                if (sampled.compress(Bitmap.CompressFormat.JPEG, quality, output) && output.size() <= 64 * 1024) {
                    return output.toByteArray()
                }
            }
            // Dense content can exceed the wire limit even at the lowest quality.
            // Shrink only the preview. The staged original is sent byte-for-byte.
            if (maxOf(sampled.width, sampled.height) <= 128) return null
            val smaller = Bitmap.createScaledBitmap(
                sampled, (sampled.width / 2).coerceAtLeast(1), (sampled.height / 2).coerceAtLeast(1), true
            )
            sampled.recycle()
            sampled = smaller
        }
    } finally {
        sampled.recycle()
    }
}
