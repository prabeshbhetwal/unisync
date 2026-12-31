package org.unisync.android.clipboard

import android.Manifest
import android.content.Context
import android.database.MatrixCursor
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.graphics.Color
import android.net.Uri
import android.os.ParcelFileDescriptor
import android.provider.MediaStore
import androidx.compose.foundation.layout.Column
import androidx.compose.ui.test.assertIsOff
import androidx.compose.ui.test.assertIsOn
import androidx.compose.ui.test.junit4.createComposeRule
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.cancelAndJoin
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withTimeoutOrNull
import org.junit.After
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import org.robolectric.shadows.ShadowSystemClock
import org.unisync.android.testClip
import org.unisync.android.ui.screens.ScreenshotSettings
import org.unisync.android.ui.state.ImageThumbnailCache
import org.unisync.android.ui.theme.UniSyncPrefs
import org.unisync.android.ui.theme.UniSyncPrefsState
import java.io.ByteArrayOutputStream
import java.io.DataOutputStream
import java.io.File
import java.io.RandomAccessFile
import java.lang.OutOfMemoryError
import java.security.MessageDigest
import java.util.zip.CRC32

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class ScreenshotCaptureTest {
    @get:Rule val compose = createComposeRule()
    @get:Rule val files = TemporaryFolder()
    private val context: Context get() = RuntimeEnvironment.getApplication()
    private val now = 1_800_000_000_123L
    private val samsung = ScreenshotRow(
        42, "Screenshot_20261230_164247_UniSync.jpg", "Screenshots", now / 1000, now, 259_400, 8
    )

    @After
    fun clearClipboardTimestamp() = LastLocalCopy.resetForTesting()

    @Test
    fun unlockWithoutUserPresentAndDelayedPublicationSaveOnlyTheNewScreenshot() =
        checkDelayedPublication(notifyInsert = true)

    @Test
    fun pendingDuringRegistrationWithoutAnotherNotificationIsStillSaved() =
        checkDelayedPublication(notifyInsert = false)

    private fun checkDelayedPublication(notifyInsert: Boolean) = runBlocking {
        val saved = CompletableDeferred<Boolean>()
        val waiting = CompletableDeferred<Unit>()
        val file = context.cacheDir.resolve("synthetic.jpg").apply {
            writeBytes(byteArrayOf(-1, -40, -1, -38, 0, 2) + ByteArray(120) + byteArrayOf(-1, -39))
        }
        var locked = true
        var queries = 0
        var saves = 0
        val publishedOnQuery = if (notifyInsert) 4 else 2
        val whileLocked = System.currentTimeMillis()
        registerProvider(context, object : FixtureProvider() {
            private var taken = 0L
            override fun getType(uri: Uri) = "image/jpeg"
            override fun query(
                uri: Uri, projection: Array<out String>?, selection: String?,
                selectionArgs: Array<out String>?, sortOrder: String?
            ) = MatrixCursor(requireNotNull(projection)).apply {
                // Simulate a writer that finalizes without sending a second notification.
                if (++queries == 1) {
                    taken = System.currentTimeMillis()
                    if (notifyInsert) requireNotNull(context).contentResolver.notifyChange(uri, null)
                }
                val lockedRow = samsung.copy(id = 41, takenMs = whileLocked, addedSeconds = whileLocked / 1000, size = 128L)
                addRow(columnNames.map { lockedRow.value(it) })
                if (queries < publishedOnQuery) return@apply
                // Real coroutine delays do not advance Robolectric's elapsed-realtime clock.
                if (queries == publishedOnQuery + 1) ShadowSystemClock.advanceBy(java.time.Duration.ofSeconds(2))
                val row = samsung.copy(takenMs = taken, addedSeconds = taken / 1000, size = 128L)
                addRow(columnNames.map { row.value(it) })
            }
            override fun openFile(uri: Uri, mode: String): ParcelFileDescriptor {
                assertEquals("42", uri.lastPathSegment)
                return ParcelFileDescriptor.open(file, ParcelFileDescriptor.MODE_READ_ONLY)
            }
        }, MediaStore.AUTHORITY)
        val watcher = launch {
            watchScreenshots(
                context,
                locked = { locked },
                status = { if (it == ScreenshotStatus.WAITING_FOR_UNLOCK) waiting.complete(Unit) },
                save = { bytes, mime, share, _, _ ->
                    saves++
                    assertEquals("image/jpeg", mime)
                    assertTrue(bytes.contentEquals(file.readBytes()))
                    saved.complete(share)
                    "synthetic"
                }
            ) { true }
        }
        try {
            assertEquals(Unit, withTimeoutOrNull(2_000) { waiting.await() })
            assertEquals(0, queries)
            locked = false
            assertEquals(false, withTimeoutOrNull(12_000) { saved.await() })
            assertTrue(queries >= publishedOnQuery + 2)
            context.contentResolver.notifyChange(MediaStore.Images.Media.EXTERNAL_CONTENT_URI, null)
            delay(350)
            assertEquals(1, saves)
            assertFalse(clipboardManager(context).hasPrimaryClip())
        } finally {
            watcher.cancelAndJoin()
        }
    }

    @Test
    fun mediaChangeDuringAQueryFailureKeepsItsFinalizationRetries() = runBlocking {
        var queries = 0
        val retried = CompletableDeferred<Unit>()
        registerProvider(context, object : FixtureProvider() {
            override fun getType(uri: Uri) = "image/jpeg"
            override fun query(
                uri: Uri, projection: Array<out String>?, selection: String?,
                selectionArgs: Array<out String>?, sortOrder: String?
            ): MatrixCursor {
                when (++queries) {
                    1 -> {
                        requireNotNull(context).contentResolver.notifyChange(uri, null)
                        error("MediaStore unavailable")
                    }
                    2 -> Unit // Image is pending. No more notifications arrive.
                    3 -> retried.complete(Unit)
                }
                return MatrixCursor(requireNotNull(projection))
            }
        }, MediaStore.AUTHORITY)
        val watcher = launch { watchScreenshots(context) { true } }
        try {
            assertEquals(Unit, withTimeoutOrNull(6_000) { retried.await() })
        } finally {
            watcher.cancelAndJoin()
        }
    }

    @Test
    fun screenOffCancelsUnlockWaitWithoutQueryingPhotos() = runBlocking {
        var enabled = true
        var waits = 0
        watchScreenshots(context, locked = { true }, status = {
            assertEquals(ScreenshotStatus.WAITING_FOR_UNLOCK, it)
            waits++
            enabled = false
        }) { enabled }
        assertEquals(1, waits)
    }

    @Test
    fun missingTakenDateNeedsAValidCaptureTimeEvenWhenInsertionWasAfterUnlock() {
        val name = java.time.Instant.ofEpochMilli(now).atZone(java.time.ZoneId.systemDefault())
            .format(java.time.format.DateTimeFormatter.ofPattern("'Screenshot_'yyyyMMdd-HHmmss'.png'", java.util.Locale.ROOT))
        val row = samsung.copy(takenMs = 0, name = name)
        val late = row.copy(addedSeconds = now / 1000 + 5)
        assertTrue(ScreenshotWindow(now - 1_500, 8, now).accepts(row, now))
        assertTrue(ScreenshotWindow(now - 1_500, 7).accepts(late, now + 5_000))
        assertEquals(now / 1000 * 1000, late.captureMs)
        assertTrue(late.captureMs < now + 100)
        for (generation in listOf(null, 7L)) {
            val window = ScreenshotWindow(now - 1_500, generation)
            assertFalse(ScreenshotWindow(now - 1, generation).accepts(row, now))
            assertTrue(window.accepts(row, now))
            assertFalse(window.accepts(row.copy(name = "Screenshot_no_date.png"), now))
            assertFalse(window.accepts(row.copy(name = "Screenshot_20240101_110000.jpg"), now))
        }
    }

    @Test
    fun screenshotIndexedBetweenVerifiedUnlockAndObserverRegistrationIsIncluded() {
        val window = ScreenshotWindow(startedMs = now - 200, generation = 8, registeredMs = now)
        assertTrue(window.accepts(samsung.copy(takenMs = now - 100), now))
        assertFalse(window.accepts(samsung.copy(takenMs = now - 201), now))
        assertFalse(window.accepts(samsung.copy(takenMs = now + 1), now + 1))
    }

    @Test
    fun screenshotPublishedAfterTheOnlyNotificationIsStillRead() = runBlocking {
        val opened = CompletableDeferred<String?>()
        var queries = 0
        registerProvider(context, object : FixtureProvider() {
            private var taken = 0L
            override fun getType(uri: Uri) = "image/jpeg"
            override fun query(
                uri: Uri, projection: Array<out String>?, selection: String?,
                selectionArgs: Array<out String>?, sortOrder: String?
            ) = MatrixCursor(requireNotNull(projection)).apply {
                // Insert after registration. The writer leaves the file pending past the first retry.
                if (++queries == 1) {
                    taken = System.currentTimeMillis()
                    requireNotNull(context).contentResolver.notifyChange(uri, null)
                }
                if (queries < 4) return@apply
                val row = samsung.copy(takenMs = taken, addedSeconds = taken / 1000, size = 128L)
                addRow(columnNames.map { row.value(it) })
            }
            override fun openFile(uri: Uri, mode: String): ParcelFileDescriptor? {
                opened.complete(uri.lastPathSegment)
                return null
            }
        }, MediaStore.AUTHORITY)
        val watcher = launch { watchScreenshots(context) { true } }
        try {
            assertEquals("42", withTimeoutOrNull(10_000) { opened.await() })
            assertEquals(4, queries)
        } finally {
            watcher.cancelAndJoin()
        }
    }

    @Test
    fun onlyNewCompletedScreenshotsAreEligible() {
        val window = ScreenshotWindow(now - 50, 7)
        assertTrue(window.accepts(samsung, now))
        assertFalse(window.accepts(samsung.copy(generation = 7, modifiedGeneration = 9), now))
        assertFalse(window.accepts(samsung.copy(takenMs = now - 10_000), now))
        assertFalse(window.accepts(samsung.copy(takenMs = now + 10_000), now))
        assertFalse(window.accepts(samsung.copy(addedSeconds = now / 1000 + 1), now))
        assertFalse(window.accepts(samsung.copy(folder = "Downloads"), now))
        assertFalse(window.accepts(samsung.copy(name = "IMG_123.png"), now))
        assertFalse(window.accepts(samsung.copy(size = 0), now))
        assertTrue(window.accepts(samsung.copy(size = MAX_IMAGE_BYTES + 1), now))
        assertFalse(window.accepts(samsung.copy(size = MAX_SCREENSHOT_BYTES + 1), now))
        assertFalse(window.accepts(samsung.copy(pending = true), now))
        assertFalse(window.accepts(samsung, now + 181_000))
        assertTrue(window.accepts(samsung.copy(id = 43, name = "Screenshot_20261230-164248.png"), now + 1))
    }

    @Test
    fun aCompletedShotIsVerifiedWithinOneTenthOfASecond() = runBlocking {
        val fixture = CaptureFixture(copy = true, share = true)
        val first = fixture.publish(42, 1)
        val next = fixture.scan()
        assertTrue("Next stability check was scheduled for $next ms", next in 1..100)
        assertTrue(fixture.captured.isEmpty())
        fixture.scan(afterMs = next)
        assertPayloads(fixture.captured, first)
        assertEquals("42", clipboardId())
        assertEquals(listOf(true), fixture.shared)
    }

    @Test
    fun writerChangesBetweenFastReadsNeverPublishAHalfWrittenFrame() = runBlocking {
        val fixture = CaptureFixture(copy = true, share = true)
        fixture.publish(42, 1)
        fixture.scan()
        val final = fixture.publish(42, 2)
        fixture.scan(afterMs = 100)
        assertTrue(fixture.shared.isEmpty())
        fixture.scan(afterMs = 100)
        fixture.scan(afterMs = 100)
        assertPayloads(fixture.captured, final)
        assertEquals("42", clipboardId())
    }

    @Test
    fun consecutiveShotsCopyInOrderEvenWhenTheSecondPredatesTheFirstClipboardWrite() = runBlocking {
        val fixture = CaptureFixture(copy = true)
        val first = fixture.publish(42, 1)
        fixture.scan()
        fixture.scan(afterMs = 2_000)
        assertEquals("42", clipboardId())

        val second = fixture.publish(43, 2, takenOffset = 500)
        fixture.scan()
        fixture.scan(afterMs = 2_000)
        assertEquals("43", clipboardId())

        // An older image arrives late with a larger provider ID.
        val late = fixture.publish(44, 3, takenOffset = 100)
        fixture.scan()
        fixture.scan(afterMs = 2_000)
        val extendedFirst = fixture.publish(42, 4, takenOffset = 1_000)
        fixture.scan()
        fixture.scan(afterMs = 2_000)
        fixture.scan(afterMs = 12_000)
        assertPayloads(fixture.captured, first, second, late, extendedFirst)
        assertEquals(listOf(null, null, null, "import-1"), fixture.predecessors)
        assertEquals("43", clipboardId())
    }

    @Test
    fun revisionsReplaceOnlyTheLastSuccessfulFrameOfThatInsertion() = runBlocking {
        val fixture = CaptureFixture()
        suspend fun saveFrame(payload: Int, generation: Long) {
            fixture.publish(42, payload)
            fixture.update(42) { it.copy(generation = generation, modifiedGeneration = payload.toLong()) }
            fixture.scan(changedIds = setOf(42L))
            fixture.scan(afterMs = 2_000)
        }
        saveFrame(1, 8)
        saveFrame(2, 8)
        saveFrame(3, 8)
        // The same provider ID with a new insertion generation is a separate screenshot.
        saveFrame(4, 12)
        assertEquals(listOf(null, "import-1", "import-2", null), fixture.predecessors)
    }

    @Test
    fun pendingRowUsesThePreciseCaptureTimeOncePublished() = runBlocking {
        val fixture = CaptureFixture(copy = true)
        fixture.publish(42, 1)
        fixture.publish(43, 2)
        val second = fixture.provider.images.getValue(42).row.addedSeconds * 1_000
        fixture.update(42) { it.copy(takenMs = second + 100) }
        fixture.update(43) { it.copy(takenMs = 0, pending = true) }
        LastLocalCopy.note(second + 400)
        fixture.scan()
        fixture.update(43) { it.copy(takenMs = second + 800, pending = false) }
        fixture.scan(afterMs = 400)
        fixture.scan(afterMs = 2_000)
        assertEquals(listOf(second + 100, 0L), fixture.historyTimes)
        assertEquals("43", clipboardId())
    }

    @Test
    fun delayedPendingScreenshotUsesTheFinalFilenameBeforeReplacingTheClipboard() = runBlocking {
        val fixture = CaptureFixture(copy = true, share = true)
        val image = fixture.publish(42, 1)
        val captured = fixture.provider.images.getValue(42).row.addedSeconds * 1_000
        val name = java.time.Instant.ofEpochMilli(captured).atZone(java.time.ZoneId.systemDefault())
            .format(java.time.format.DateTimeFormatter.ofPattern("'Screenshot_'yyyyMMdd_HHmmss'_Gallery.jpg'", java.util.Locale.ROOT))
        fixture.update(42) { it.copy(name = "Screenshot_pending.jpg", takenMs = 0, pending = true, addedSeconds = it.addedSeconds + 3) }
        LastLocalCopy.note(captured + 1_500)
        fixture.scan(afterMs = 4_000)
        fixture.update(42) { it.copy(name = name, pending = false) }
        fixture.scan(afterMs = 400)
        fixture.scan(afterMs = 2_000)
        assertPayloads(fixture.captured, image)
        assertEquals(listOf(captured), fixture.historyTimes)
        assertEquals(null, clipboardId())
    }

    @Test
    fun delayedPendingScreenshotCannotOutrankANewerCapture() = runBlocking {
        val fixture = CaptureFixture(copy = true)
        fixture.publish(42, 1)
        val captured = fixture.provider.images.getValue(42).row.takenMs
        fixture.update(42) { it.copy(takenMs = 0, pending = true, addedSeconds = it.addedSeconds + 3) }
        fixture.scan(afterMs = 4_000)
        fixture.update(42) { it.copy(takenMs = captured, pending = false) }
        fixture.publish(43, 2, takenOffset = 1_500)
        fixture.scan(afterMs = 400)
        fixture.scan(afterMs = 2_000)
        assertEquals(listOf(captured, 0L), fixture.historyTimes)
        assertEquals("43", clipboardId())
    }

    @Test
    fun pendingInsertionTimeCannotSuppressANewerCompletedScreenshot() = runBlocking {
        val fixture = CaptureFixture(copy = true, share = true)
        val older = fixture.publish(42, 1)
        val captured = fixture.provider.images.getValue(42).row.takenMs
        fixture.update(42) { it.copy(takenMs = 0, pending = true, addedSeconds = it.addedSeconds + 3) }
        val newer = fixture.publish(43, 2, takenOffset = 1_500)
        fixture.scan(afterMs = 4_000)
        fixture.scan(afterMs = 2_000)
        assertEquals("43", clipboardId())

        fixture.update(42) { it.copy(takenMs = captured, pending = false) }
        fixture.scan(afterMs = 400)
        fixture.scan(afterMs = 2_000)
        assertPayloads(fixture.captured, newer, older)
        assertEquals(listOf(0L, captured), fixture.historyTimes)
        assertEquals("43", clipboardId())
    }

    @Test
    fun pendingScreenshotWithAKnownNewerTimeStillTakesPriority() = runBlocking {
        val fixture = CaptureFixture(copy = true)
        fixture.publish(42, 1)
        val captured = fixture.provider.images.getValue(42).row.takenMs
        fixture.publish(43, 2, takenOffset = 500)
        fixture.update(43) { it.copy(pending = true) }
        fixture.scan()
        fixture.scan(afterMs = 2_000)
        assertEquals(null, clipboardId())

        fixture.update(43) { it.copy(pending = false) }
        fixture.scan(afterMs = 400)
        fixture.scan(afterMs = 2_000)
        assertEquals(listOf(captured, 0L), fixture.historyTimes)
        assertEquals("43", clipboardId())
    }

    @Test
    fun aTimestampFromALaterRewriteCannotMoveAPendingCapturePastANewerCopy() = runBlocking {
        val fixture = CaptureFixture(copy = true)
        fixture.publish(42, 1)
        val second = fixture.provider.images.getValue(42).row.addedSeconds * 1_000
        fixture.update(42) { it.copy(takenMs = 0, pending = true) }
        fixture.scan()
        LastLocalCopy.note(second + 2_100)
        fixture.update(42) { it.copy(takenMs = second + 2_500, pending = false) }
        fixture.scan(afterMs = 3_000)
        fixture.scan(afterMs = 2_000)
        assertEquals(listOf(second), fixture.historyTimes)
        assertEquals(null, clipboardId())

        // A scrolling rewrite cannot revise the ordering decision after the first stable image.
        fixture.publish(42, 2)
        fixture.update(42) { it.copy(takenMs = second + 500) }
        fixture.scan(changedId = 42L)
        fixture.scan(afterMs = 2_000)
        assertEquals(listOf(second, second), fixture.historyTimes)
        assertEquals(null, clipboardId())
    }

    @Test
    fun burstImportsEveryStableImageAcrossBoundedScans() = runBlocking {
        val fixture = CaptureFixture(copy = true)
        val expected = (42L..47L).map { id -> fixture.publish(id, id.toInt(), takenOffset = id) }
        fixture.scan()
        assertEquals(4, fixture.provider.opens)
        repeat(4) { fixture.scan(afterMs = 2_000) }
        assertPayloads(fixture.captured, *expected.toTypedArray())
        assertEquals("47", clipboardId())
    }

    @Test
    fun aNewerLocalCopyWinsOverDelayedScreenshotFinalization() = runBlocking {
        val fixture = CaptureFixture(copy = true)
        val screenshot = fixture.publish(42, 1)
        fixture.scan()
        context.writeTextClip("Local", "Keep local")
        fixture.scan(afterMs = 2_000)
        assertPayloads(fixture.captured, screenshot)
        assertEquals("Keep local", clipboardManager(context).primaryClip?.getItemAt(0)?.text)
    }

    @Test
    fun incomingPasteDuringScrollIsKeptAndFinalFrameSharesAsHistoryOnly() = runBlocking {
        val fixture = CaptureFixture(copy = true, share = true)
        val first = fixture.publish(42, 1)
        fixture.scan()
        fixture.scan(afterMs = 2_000)
        assertEquals("42", clipboardId())
        val originalTime = fixture.provider.images.getValue(42).row.captureMs
        context.writeRemoteClip(testClip("Keep remote"), System.currentTimeMillis())
        val final = fixture.publish(42, 2)
        fixture.scan(afterMs = 2_000)
        fixture.scan(afterMs = 2_000)
        assertPayloads(fixture.captured, first, final)
        assertEquals(listOf(true, true), fixture.shared)
        assertEquals(listOf(0L, originalTime), fixture.historyTimes)
        assertEquals("Keep remote", clipboardManager(context).primaryClip?.getItemAt(0)?.text)
    }

    @Test
    fun wholeSecondExifNeverRoundsForwardOverANewerCopy() = runBlocking {
        val fixture = CaptureFixture(copy = true, share = true)
        fixture.publish(42, 1)
        val second = fixture.provider.images.getValue(42).row.captureMs / 1000 * 1000
        fixture.update(42) { it.copy(takenMs = second) }
        LastLocalCopy.note(second + 50)
        fixture.scan()
        fixture.scan(afterMs = 2_000)
        assertEquals(listOf(second), fixture.historyTimes)
        assertEquals(null, clipboardId())
    }

    @Test
    fun newerCopyWhileNativeImportRunsForcesHistoryOnly() = runBlocking {
        val fixture = CaptureFixture(copy = true, share = true)
        fixture.publish(42, 1)
        fixture.scan()
        fixture.duringImport = { context.writeTextClip("Local", "Keep me") }
        fixture.scan(afterMs = 2_000)
        assertEquals(listOf(fixture.provider.images.getValue(42).row.captureMs), fixture.historyTimes)
        assertEquals("Keep me", clipboardManager(context).primaryClip?.getItemAt(0)?.text)
    }

    @Test
    fun coalescedChangesWakeAllRewrittenRowsInBackoff() = runBlocking {
        val fixture = CaptureFixture(share = true)
        val first = fixture.publish(42, 1)
        val second = fixture.publish(43, 2)
        fixture.scan()
        for (delay in listOf(2L, 2L, 4L, 8L)) fixture.scan(afterMs = delay * 1_000)
        val finalA = fixture.publish(42, 3)
        val finalB = fixture.publish(43, 4)
        val pending = ScreenshotChanges()
        listOf(42L, 43L, 43L, 0L).forEach(pending::add)
        fixture.scan(afterMs = 400, changedIds = pending.drain())
        assertTrue(pending.drain().isEmpty())
        fixture.scan(afterMs = 2_000)
        assertPayloads(fixture.captured, first, second, finalA, finalB)
    }

    @Test
    fun sameRowNotificationBypassesBackoffAndSilentFinalScanCoversTheDeadline() = runBlocking {
        for (notification in listOf(42L, 0L, null)) {
            val fixture = CaptureFixture(share = true)
            val first = fixture.publish(42, 1)
            fixture.scan()
            // Bring the unchanged image to 30 s backoff, 153 s after capture.
            for (delay in listOf(2L, 2L, 4L, 8L, 16L, 30L, 30L, 30L, 30L)) {
                fixture.scan(afterMs = delay * 1_000)
            }
            val final = fixture.publish(42, 2)
            fixture.scan(afterMs = if (notification == null) 27_400 else 2_000, changedId = notification)
            fixture.scan(afterMs = 2_400)
            assertPayloads(fixture.captured, first, final)
        }
    }

    @Test
    fun silentScrollCaptureImportsFinalBytesWithoutDuplicatingMetadataOnlyChanges() = runBlocking {
        val fixture = CaptureFixture(share = true)
        val first = fixture.publish(42, 1)
        fixture.scan()
        fixture.scan(afterMs = 2_000)
        assertPayloads(fixture.captured, first)

        // The file grows without changing its URI or reported metadata and the provider stays silent.
        val extended = fixture.publish(42, 2, size = 256, reportedSize = 128)
        fixture.scan(afterMs = 2_000)
        assertPayloads(fixture.captured, first)
        fixture.scan(afterMs = 2_000)
        fixture.update(42) { it.copy(modifiedGeneration = 12, size = 256) }
        fixture.scan()
        fixture.scan(afterMs = 12_000)
        assertPayloads(fixture.captured, first, extended)
        assertEquals(listOf(true, true), fixture.shared)
    }

    @Test
    fun optionalPreviewFailureStillImportsAndCleansTheCompleteOriginal() = runBlocking {
        for (failure in listOf(IllegalStateException("decoder"), OutOfMemoryError("bitmap"))) {
            val fixture = CaptureFixture(share = true, preview = { throw failure })
            fixture.publish(42, 1)
            val source = fixture.provider.images.getValue(42).file
            RandomAccessFile(source, "rw").use {
                it.seek(MAX_IMAGE_BYTES + 1)
                it.write(byteArrayOf(-1, -39))
            }
            var saved: File? = null
            fixture.saveLarge = { stage, _, share, thumb ->
                assertTrue(share)
                assertEquals(null, thumb)
                assertEquals(source.length(), stage.length())
                saved = stage
                "saved"
            }
            fixture.scan()
            fixture.scan(afterMs = 2_000)
            assertFalse(checkNotNull(saved).exists())
        }
    }

    @Test
    fun optingOutWhileSavingCancelsEvenASharedScreenshot() = runBlocking {
        val fixture = CaptureFixture(copy = true, share = true)
        fixture.publish(42, 1)
        fixture.scan()
        fixture.duringImport = { fixture.active = false }
        fixture.scan(afterMs = 2_000)
        assertEquals(listOf(-1L), fixture.historyTimes)
        assertEquals(null, clipboardId())
    }

    @Test
    @GraphicsMode(GraphicsMode.Mode.NATIVE)
    fun oversizedScrollCaptureUsesABoundedPreviewAndCleansThePrivateImport() = runBlocking {
        val fixture = CaptureFixture(expectedMime = "image/png")
        fixture.publish(42, 0)
        val source = fixture.provider.images.getValue(42).file
        val image = Bitmap.createBitmap(240, 3600, Bitmap.Config.ARGB_8888)
        image.eraseColor(Color.BLUE)
        val png = ByteArrayOutputStream().use { out ->
            check(image.compress(Bitmap.CompressFormat.PNG, 100, out))
            out.toByteArray()
        }
        image.recycle()
        // Valid ancillary chunks take the file over the JNI byte array limit
        // without requiring a huge bitmap or compressing random pixels.
        DataOutputStream(source.outputStream().buffered()).use { out ->
            out.write(png, 0, 33)
            val type = "usIt".encodeToByteArray()
            val payload = ByteArray(64 * 1024)
            val crc = CRC32().apply { update(type); update(payload) }.value.toInt()
            repeat(256) {
                out.writeInt(payload.size)
                out.write(type)
                out.write(payload)
                out.writeInt(crc)
            }
            out.write(png, 33, png.size - 33)
        }
        assertTrue(source.length() > MAX_IMAGE_BYTES)
        val local = testClip("", id = "local-long-image").copy(
            primaryType = "Image", totalSizeBytes = source.length(), blobCached = true
        )
        val sampled = checkNotNull(ImageThumbnailCache.loadLargeDetail(local) { source })
        assertEquals(3600, sampled.height)
        assertEquals(240, sampled.width)
        var reads = 0
        val missing = ImageThumbnailCache.loadLargeDetail(local.copy(blobCached = false)) { reads++; source }
        assertEquals(null, missing)
        assertEquals(0, reads)
        var saved = 0
        var stage: File? = null
        fixture.saveLarge = { file, mime, shared, preview ->
            saved++
            stage = file
            assertEquals("image/png", mime)
            assertFalse(shared)
            assertEquals(source.length(), file.length())
            fun digest(input: File): ByteArray {
                val hash = MessageDigest.getInstance("SHA-256")
                input.forEachBlock { bytes, count -> hash.update(bytes, 0, count) }
                return hash.digest()
            }
            assertArrayEquals(digest(source), digest(file))
            val thumbnail = checkNotNull(preview)
            assertTrue(thumbnail.size in 1..64 * 1024)
            val bounds = BitmapFactory.Options().apply { inJustDecodeBounds = true }
            BitmapFactory.decodeByteArray(thumbnail, 0, thumbnail.size, bounds)
            assertEquals(3600, bounds.outHeight)
            "long"
        }
        // The reported MediaStore size is still the 128 bytes from the initial publication.
        fixture.scan()
        fixture.scan(afterMs = 2_000)
        fixture.scan(afterMs = 10_000)
        assertEquals(1, saved)
        assertFalse(checkNotNull(stage).exists())
        assertTrue(fixture.captured.isEmpty())
    }

    @Test
    @GraphicsMode(GraphicsMode.Mode.NATIVE)
    fun denseScreenshotStillHasAZoomablePreviewWhenQualityAloneCannotFitIt() {
        val image = files.newFile("dense.png")
        val random = kotlin.random.Random(42)
        val pixels = IntArray(896 * 896) { random.nextInt() or Color.BLACK }
        val source = Bitmap.createBitmap(pixels, 896, 896, Bitmap.Config.ARGB_8888)
        image.outputStream().use { check(source.compress(Bitmap.CompressFormat.PNG, 100, it)) }
        source.recycle()
        val original = image.readBytes()
        val preview = checkNotNull(screenshotPreview(image))
        assertTrue(preview.size in 1..64 * 1024)
        val decoded = checkNotNull(BitmapFactory.decodeByteArray(preview, 0, preview.size))
        assertTrue(decoded.width in 128 until 896)
        assertEquals(decoded.width, decoded.height)
        decoded.recycle()
        assertArrayEquals(original, image.readBytes())
    }

    @Test
    @GraphicsMode(GraphicsMode.Mode.NATIVE)
    fun webpNeedsTheEntireRiffPayloadBeforeCapture() = runBlocking {
        val fixture = CaptureFixture(expectedMime = "image/webp")
        fixture.publish(42, 1)
        val source = fixture.provider.images.getValue(42).file
        val image = Bitmap.createBitmap(32, 64, Bitmap.Config.ARGB_8888)
        image.eraseColor(Color.RED)
        val webp = ByteArrayOutputStream().use { out ->
            check(image.compress(Bitmap.CompressFormat.WEBP_LOSSLESS, 100, out))
            out.toByteArray()
        }
        image.recycle()
        source.writeBytes(webp.copyOf(webp.size - 1))
        fixture.scan()
        fixture.scan(afterMs = 2_000)
        assertTrue(fixture.captured.isEmpty())
        source.writeBytes(webp)
        fixture.scan()
        fixture.scan(afterMs = 2_000)
        assertPayloads(fixture.captured, webp)
    }

    @Test
    @GraphicsMode(GraphicsMode.Mode.NATIVE)
    fun longPngWithAnUnchangedProviderSizeIsImportedThroughItsLastPixel() = runBlocking {
        val fixture = CaptureFixture(share = true, expectedMime = "image/png")
        fixture.publish(42, 0)
        fixture.update(42) { it.copy(name = "Screenshot_20261230.png") }
        val file = fixture.provider.images.getValue(42).file
        val bitmap = Bitmap.createBitmap(64, 7_200, Bitmap.Config.ARGB_8888)
        bitmap.eraseColor(Color.BLUE)
        bitmap.setPixel(63, 7_199, Color.RED)
        val bytes = ByteArrayOutputStream().use { output ->
            check(bitmap.compress(Bitmap.CompressFormat.PNG, 100, output))
            output.toByteArray()
        }
        bitmap.recycle()
        file.writeBytes(bytes.copyOf(bytes.size - 12))
        fixture.scan()
        fixture.scan(afterMs = 2_000)
        assertTrue(fixture.captured.isEmpty())
        file.writeBytes(bytes)
        fixture.scan()
        fixture.scan(afterMs = 2_000)
        fixture.scan(afterMs = 12_000)
        assertPayloads(fixture.captured, bytes)
        assertEquals(listOf(true), fixture.shared)
    }

    @Test
    fun longScrollUpdatesAndRecompressedBytesAreDetectedWithoutAnAdditionalNotification() = runBlocking {
        val fixture = CaptureFixture(copy = true)
        val first = fixture.publish(42, 1)
        fixture.scan()
        fixture.scan(afterMs = 2_000)
        val extended = fixture.publish(42, 2, size = 512, reportedSize = 128)
        fixture.scan(afterMs = 72_000)
        fixture.scan(afterMs = 2_000)
        val final = fixture.publish(42, 3, size = 256, reportedSize = 512)
        fixture.scan()
        fixture.scan(afterMs = 2_000)
        assertPayloads(fixture.captured, first, extended, final)
        assertEquals("42", clipboardId())
    }

    @Test
    fun embeddedJpegPreviewDoesNotFinishAPartiallyWrittenScreenshot() = runBlocking {
        val fixture = CaptureFixture(share = true)
        fixture.publish(42, 0)
        val source = fixture.provider.images.getValue(42).file
        // The APP1 segment contains a thumbnail with its own JPEG end marker.
        val partial = byteArrayOf(
            -1, -40, -1, -32, 0, 4, 0, 0,
            -1, -31, 0, 12, 69, 120, 105, 102, 0, 0, -1, -40, -1, -39,
            -1, -38, 0, 2, 1, 2, 3
        )
        source.writeBytes(partial)
        fixture.scan()
        fixture.scan(afterMs = 2_000)
        assertTrue(fixture.shared.isEmpty())
        // Keep vendor metadata following the actual end of the image.
        val finished = partial + byteArrayOf(4, 5, -1, -39) + "SEFT".encodeToByteArray()
        source.writeBytes(finished)
        fixture.scan(changedId = 42)
        fixture.scan(afterMs = 2_000)
        assertPayloads(fixture.captured, finished)
        assertEquals(listOf(true), fixture.shared)
    }

    @Test
    @GraphicsMode(GraphicsMode.Mode.NATIVE)
    fun realJpegWithAVendorTrailerPreservesTheLastPixelAndAllMetadata() = runBlocking {
        val fixture = CaptureFixture()
        fixture.publish(42, 1)
        val file = fixture.provider.images.getValue(42).file
        val bitmap = Bitmap.createBitmap(108, 2_400, Bitmap.Config.ARGB_8888)
        bitmap.eraseColor(Color.WHITE)
        file.outputStream().use { check(bitmap.compress(Bitmap.CompressFormat.JPEG, 90, it)) }
        bitmap.recycle()
        file.appendBytes(ByteArray(65_536) + "SEFT".encodeToByteArray())
        fixture.scan()
        fixture.scan(afterMs = 2_000)
        assertPayloads(fixture.captured, file.readBytes())
        val image = checkNotNull(BitmapFactory.decodeStream(fixture.captured.single().inputStream()))
        assertEquals(Color.WHITE, image.getPixel(107, 2_399))
        image.recycle()
    }

    @Test
    fun nonLeadingJpegThumbnailsAndFillBytesAreNotTheMainImage() = runBlocking {
        val fixture = CaptureFixture(share = true)
        fixture.publish(42, 0)
        val source = fixture.provider.images.getValue(42).file
        val header = byteArrayOf(
            -1, -40, -1, -37, 0, 4, 1, 2, // SOI, DQT
            -1, -1, -31, 0, 8, 0, 1, -1, -40, -1, -39 // fill byte, APP1 with nested EOI
        )
        source.writeBytes(header)
        fixture.scan()
        fixture.scan(afterMs = 2_000)
        assertTrue(fixture.shared.isEmpty())
        val scan = byteArrayOf(-1, -38, 0, 2, 1, -1, 0, -39, 2, -1, -47, 3)
        // Progressive images can also have length-delimited segments between scans.
        val partial = header + scan + byteArrayOf(-1, -2, 0, 4, -1, -39) + scan
        source.writeBytes(partial)
        fixture.scan(changedId = 42)
        fixture.scan(afterMs = 2_000)
        assertTrue(fixture.shared.isEmpty())
        val finished = partial + byteArrayOf(-1, -39) + "SEFT".encodeToByteArray()
        source.writeBytes(finished)
        fixture.scan(changedId = 42)
        fixture.scan(afterMs = 2_000)
        assertPayloads(fixture.captured, finished)
    }

    @Test
    fun largeJpegNeedsAnEndMarkerOutsideMetadataAcrossBufferBoundaries() = runBlocking {
        val fixture = CaptureFixture(share = true, preview = { null })
        fixture.publish(42, 1)
        val source = fixture.provider.images.getValue(42).file
        RandomAccessFile(source, "rw").use {
            it.setLength(0)
            it.write(byteArrayOf(-1, -40, -1, -38, 0, 2))
            it.seek(MAX_IMAGE_BYTES + 65_535L)
            it.write(byteArrayOf(-1, -2, 0, 4, -1, -39, -1, -38, 0, 2, 1, 2))
        }
        var saves = 0
        fixture.saveLarge = { file, mime, _, _ ->
            assertEquals(source.length(), file.length())
            assertEquals("image/jpeg", mime)
            saves++
            "large"
        }
        fixture.scan()
        fixture.scan(afterMs = 2_000)
        assertEquals(0, saves)
        source.appendBytes(byteArrayOf(-1, -39))
        fixture.scan(changedId = 42)
        fixture.scan(afterMs = 2_000)
        assertEquals(1, saves)
    }

    @Test
    fun onlyAStableFinishedImageIsSharedWhenScrollCaptureReplacesTheInitialFrame() = runBlocking {
        val fixture = CaptureFixture(share = true)
        fixture.publish(42, 1)
        fixture.scan()
        fixture.publish(42, 2)
        fixture.scan(afterMs = 2_000)
        assertTrue(fixture.captured.isEmpty())
        fixture.provider.images.getValue(42).file.writeBytes(byteArrayOf(-1, -40, -1, 0))
        fixture.scan()
        fixture.scan(afterMs = 2_000)
        assertTrue(fixture.shared.isEmpty())
        val final = fixture.publish(42, 3)
        fixture.scan()
        fixture.scan(afterMs = 2_000)
        assertPayloads(fixture.captured, final)
        assertEquals(listOf(true), fixture.shared)
    }

    @Test
    fun coldStartAndNewConsentNeverRoundTheCutoffBackwards() {
        val wholeSecond = samsung.copy(takenMs = now / 1000 * 1000)
        assertTrue(ScreenshotWindow(now - 1_500, 7).accepts(wholeSecond, now))
        assertFalse(ScreenshotWindow(now - 10, 7).accepts(wholeSecond, now))
        assertFalse(ScreenshotWindow(now - 10, 8).accepts(wholeSecond, now))
        assertFalse(ScreenshotWindow(now - 10, null).accepts(wholeSecond, now))
    }

    @Test
    fun roundedUnlockNeedsAFreshInsertionInTheSameLibrary() {
        val shot = samsung.copy(takenMs = now / 1000 * 1000)
        val session = ScreenshotSession()
        val first = session.open(now - 10, 7, now, "primary")
        assertFalse(first.accepts(shot, now))
        assertFalse(session.open(now - 10, 7, now, "primary").accepts(shot, now))
        // The shutter can beat observer registration. Insertion 8 was not present before lock.
        session.lock()
        val resumed = session.open(now - 10, 8, now, "primary")
        assertTrue(resumed.accepts(shot, now))
        assertTrue(resumed.accepts(shot.copy(generation = 9), now))
        assertFalse(resumed.accepts(shot.copy(generation = 7, modifiedGeneration = 10), now))
        assertFalse(resumed.accepts(shot.copy(generation = 7, takenMs = now - 5), now))
        assertFalse(resumed.accepts(shot.copy(generation = 0), now))
        assertFalse(resumed.accepts(shot.copy(takenMs = now - 50), now))
        assertFalse(resumed.accepts(shot.copy(takenMs = shot.takenMs - 1_000), now))
        assertFalse(resumed.accepts(shot.copy(folder = "Downloads"), now))
        assertFalse(resumed.accepts(shot.copy(pending = true), now))
        assertFalse(resumed.accepts(shot, now + 181_000))
        resumed.noteInsertion(shot.copy(generation = 9))
        session.lock()
        assertFalse(session.open(now - 10, 10, now, "primary").accepts(shot.copy(generation = 9), now))
        session.lock()
        assertFalse(session.open(now - 10, 10, now, "reindexed").accepts(shot.copy(generation = 11), now))
        session.lock()
        assertFalse(session.open(now - 10, 6, now, "reindexed").accepts(shot, now))
        session.lock()
        assertFalse(session.open(now - 10, null, now, null).accepts(shot, now))
    }

    @Test
    fun aServiceStartingLockedCanRecoverOnlyFreshRowsAfterUnlock() {
        val session = ScreenshotSession()
        session.lock()
        val window = session.open(now - 10, 7, now, "primary")
        val stamp = java.time.Instant.ofEpochMilli(now).atZone(java.time.ZoneId.systemDefault())
            .format(java.time.format.DateTimeFormatter.ofPattern("yyyyMMdd_HHmmss", java.util.Locale.ROOT))
        val named = samsung.copy(takenMs = 0, name = "Screenshot_${stamp}_Gallery.png")
        assertTrue(window.accepts(named, now))
        assertTrue(window.localAtUnlock(named))
        assertFalse(window.accepts(named.copy(generation = 7), now))
        assertFalse(window.accepts(named.copy(name = "Screenshot_no_timestamp.png"), now))
        assertFalse(window.localAtUnlock(named.copy(takenMs = now - 5)))
    }

    @Test
    fun unlockSecondIsLocalOnlyEvenWhenScrollingChangesItsTimestamp() = runBlocking {
        val fixture = CaptureFixture(copy = true, share = true)
        val first = fixture.publish(42, 1)
        val second = fixture.provider.images.getValue(42).row.addedSeconds * 1_000
        fixture.update(42) { it.copy(takenMs = second) }
        val session = ScreenshotSession()
        session.open(second - 5_000, 7, second - 4_000, "primary")
        session.lock()
        fixture.resume(session, second + 10)
        fixture.scan()
        fixture.scan(afterMs = 100)
        assertPayloads(fixture.captured, first)
        assertEquals(listOf(false), fixture.shared)
        assertEquals(listOf(second), fixture.historyTimes)
        assertEquals(null, clipboardId())

        val extended = fixture.publish(42, 2)
        fixture.update(42) { it.copy(takenMs = second + 500) }
        fixture.scan(changedId = 42L)
        fixture.scan(afterMs = 100)
        assertPayloads(fixture.captured, first, extended)
        assertEquals(listOf(false, false), fixture.shared)
        assertEquals(listOf(second, second), fixture.historyTimes)
        assertEquals(listOf(null, "import-1"), fixture.predecessors)
        assertEquals(null, clipboardId())

        fixture.publish(43, 3, takenOffset = 1_000)
        fixture.update(43) { it.copy(generation = 9) }
        fixture.scan(afterMs = 1_000)
        fixture.scan(afterMs = 100)
        assertEquals(listOf(false, false, true), fixture.shared)
        assertEquals("43", clipboardId())
    }

    @Test
    fun permissionRevocationClearsAllOptInsEvenIfAccessIsRestoredLater() {
        val app = shadowOf(RuntimeEnvironment.getApplication())
        app.grantPermissions(Manifest.permission.READ_MEDIA_IMAGES)
        val prefs = UniSyncPrefsState(context)
        prefs.updateScreenshots(true)
        prefs.updateCopyScreenshots(true)
        prefs.updateShareScreenshots(true)
        app.denyPermissions(Manifest.permission.READ_MEDIA_IMAGES)
        clearRevokedScreenshotAccess(context)
        app.grantPermissions(Manifest.permission.READ_MEDIA_IMAGES)
        val reopened = UniSyncPrefsState(context)
        assertFalse(reopened.screenshots || reopened.copyScreenshots || reopened.shareScreenshots)
    }

    @Test
    fun writerReturningToPendingDuringReadCannotImportTheStaleFrame() = runBlocking {
        val fixture = CaptureFixture()
        fixture.publish(42, 1)
        fixture.scan()
        fixture.provider.afterOpen = {
            fixture.update(42) { it.copy(pending = true) }
        }
        fixture.scan(afterMs = 2_000)
        assertTrue(fixture.captured.isEmpty())
        fixture.scan(afterMs = 8_000)
        assertEquals(2, fixture.provider.opens)

        fixture.provider.afterOpen = null
        val final = fixture.publish(42, 2, size = 256)
        fixture.update(42) { it.copy(modifiedGeneration = 12) }
        fixture.scan()
        fixture.scan(afterMs = 2_000)
        assertPayloads(fixture.captured, final)
        assertEquals(listOf(false), fixture.shared)
    }

    @Test
    fun lockDuringReadDiscardsTheImageAndTheNextWindowCannotBackfillIt() = runBlocking {
        val fixture = CaptureFixture()
        fixture.publish(42, 1)
        fixture.scan()
        fixture.provider.afterOpen = { fixture.active = false }
        fixture.scan(afterMs = 2_000)
        assertTrue(fixture.captured.isEmpty())

        fixture.provider.afterOpen = null
        fixture.active = true
        fixture.startNewWindow()
        fixture.scan()
        fixture.scan(afterMs = 2_000)
        assertEquals(2, fixture.provider.opens)
        assertTrue(fixture.captured.isEmpty())
    }

    @Test
    fun oldAndroidWithoutGenerationOrTakenDateSkipsAmbiguousRowsAtOptIn() {
        val name = java.time.Instant.ofEpochMilli(now).atZone(java.time.ZoneId.systemDefault())
            .format(java.time.format.DateTimeFormatter.ofPattern("'Screenshot_'yyyyMMdd_HHmmss'.jpg'", java.util.Locale.ROOT))
        val row = samsung.copy(takenMs = 0, generation = 0, name = name)
        assertFalse(ScreenshotWindow(now - 1, null).accepts(row, now))
        assertTrue(ScreenshotWindow(now - 1500, null).accepts(row, now))
    }

    @Test
    fun limitedPhotoAccessCannotEnableFutureCapture() {
        val app = shadowOf(RuntimeEnvironment.getApplication())
        app.denyPermissions(Manifest.permission.READ_MEDIA_IMAGES)
        app.grantPermissions(Manifest.permission.READ_MEDIA_VISUAL_USER_SELECTED)
        assertFalse(canReadNewScreenshots(context))
        app.grantPermissions(Manifest.permission.READ_MEDIA_IMAGES)
        assertTrue(canReadNewScreenshots(context))
    }

    @Test
    fun savingCopyingAndSharingAreIndependentOptInsAndDisablingResetsBoth() {
        shadowOf(RuntimeEnvironment.getApplication()).grantPermissions(Manifest.permission.READ_MEDIA_IMAGES)
        val prefs = UniSyncPrefsState(context)
        assertFalse(prefs.screenshots || prefs.copyScreenshots || prefs.shareScreenshots)
        compose.setContent { Column { ScreenshotSettings(prefs) } }
        val capture = compose.onNodeWithText("Add new screenshots to Clips")
        capture.assertIsOff().performClick()
        capture.assertIsOn()
        compose.onNodeWithText("Capture paused. Check that Background sync is running.").assertExists()
        val copy = compose.onNodeWithText("Copy screenshots on this phone")
        val share = compose.onNodeWithText("Share screenshots with paired devices")
        share.assertIsOff().performClick()
        copy.assertIsOff()
        assertTrue(UniSyncPrefs.shareScreenshots(context))
        assertFalse(UniSyncPrefs.copyScreenshots(context))
        copy.performClick()
        copy.assertIsOn()
        share.performClick()
        share.assertIsOff()
        assertTrue(UniSyncPrefs.copyScreenshots(context))
        assertFalse(UniSyncPrefs.shareScreenshots(context))
        capture.performClick()
        val reopened = UniSyncPrefsState(context)
        assertFalse(reopened.screenshots || reopened.copyScreenshots || reopened.shareScreenshots)
    }

    private fun clipboardId(): String? = clipboardManager(context).primaryClip?.getItemAt(0)?.uri?.lastPathSegment

    private fun assertPayloads(actual: List<ByteArray>, vararg expected: ByteArray) {
        assertEquals(expected.size, actual.size)
        expected.zip(actual).forEach { (expectedBytes, actualBytes) -> assertArrayEquals(expectedBytes, actualBytes) }
    }

    private fun ScreenshotRow.value(column: String): Any = when (column) {
        MediaStore.Images.Media._ID -> id
        MediaStore.Images.Media.DISPLAY_NAME -> name
        MediaStore.Images.Media.BUCKET_DISPLAY_NAME -> folder
        MediaStore.Images.Media.DATE_ADDED -> addedSeconds
        MediaStore.Images.Media.DATE_TAKEN -> takenMs
        MediaStore.Images.Media.SIZE -> size
        MediaStore.Images.Media.DATE_MODIFIED -> modifiedSeconds
        MediaStore.Images.Media.GENERATION_ADDED -> generation
        MediaStore.Images.Media.GENERATION_MODIFIED -> modifiedGeneration
        MediaStore.Images.Media.IS_PENDING -> if (pending) 1 else 0
        else -> error("Unexpected projection column $column")
    }

    private data class FixtureImage(val row: ScreenshotRow, val file: File)

    private inner class ScreenshotProvider : FixtureProvider() {
        val images = mutableMapOf<Long, FixtureImage>()
        var opens = 0
        var afterOpen: (() -> Unit)? = null

        override fun getType(uri: Uri) = "image/jpeg"

        override fun query(
            uri: Uri, projection: Array<out String>?, selection: String?,
            selectionArgs: Array<out String>?, sortOrder: String?
        ) = MatrixCursor(requireNotNull(projection)).apply {
            val id = selectionArgs?.takeIf { it.size > 2 }?.last()?.toLong()
            images.values.sortedByDescending { it.row.id }.forEach { image ->
                if (id == null || image.row.id == id) addRow(columnNames.map { image.row.value(it) })
            }
        }

        override fun openFile(uri: Uri, mode: String): ParcelFileDescriptor? {
            val id = uri.lastPathSegment?.toLongOrNull() ?: return null
            val image = images[id] ?: return null
            opens++
            return ParcelFileDescriptor.open(image.file, ParcelFileDescriptor.MODE_READ_ONLY).also { afterOpen?.invoke() }
        }
    }

    private inner class CaptureFixture(
        private val copy: Boolean = false,
        private val share: Boolean = false,
        private val expectedMime: String = "image/jpeg",
        private val preview: (File) -> ByteArray? = ::screenshotPreview
    ) {
        private val start = System.currentTimeMillis() - 5_000L
        private var elapsed = 0L
        val provider = ScreenshotProvider()
        val captured = mutableListOf<ByteArray>()
        val shared = mutableListOf<Boolean>()
        val predecessors = mutableListOf<String?>()
        val historyTimes = mutableListOf<Long>()
        var duringImport: () -> Unit = {}
        var saveLarge: ((File, String, Boolean, ByteArray?) -> String?)? = null
        var active = true
        private var watcher = watcher(start - 1_000)

        init { registerProvider(context, provider, MediaStore.AUTHORITY) }

        private fun watcher(startedMs: Long, window: ScreenshotWindow = ScreenshotWindow(startedMs, 7)) = ScreenshotWatcher(
            context, window, copy, share,
            save = { bytes, mime, share, previous, historyAtMs ->
                predecessors.add(previous)
                assertEquals(expectedMime, mime)
                captured.add(bytes)
                shared.add(share)
                duringImport()
                historyTimes.add(historyAtMs.asLong)
                "import-${captured.size}"
            },
            saveLarge = { file, mime, share, preview, previous, historyAtMs ->
                predecessors.add(previous)
                historyTimes.add(historyAtMs.asLong)
                checkNotNull(saveLarge)(file, mime, share, preview)
            },
            preview = preview, visible = { true }, wallClock = { start + 1_000 + elapsed }, elapsedClock = { elapsed }
        )

        fun startNewWindow() { watcher = watcher(start + 1_000 + elapsed) }

        fun resume(session: ScreenshotSession, unlockedAt: Long) {
            watcher = watcher(unlockedAt, session.open(unlockedAt, 7, start + 1_000 + elapsed, "primary"))
        }

        fun publish(
            id: Long, payload: Int, takenOffset: Long = 0, size: Int = 128, reportedSize: Long = size.toLong()
        ): ByteArray {
            val taken = start + takenOffset
            val bytes = ByteArray(size) { payload.toByte() }.apply {
                // Synthetic scan payload framed by JPEG SOI, SOS and EOI markers.
                byteArrayOf(-1, -40, -1, -38, 0, 2).copyInto(this)
                this[lastIndex - 1] = -1
                this[lastIndex] = -39
            }
            val file = files.newFile().apply { writeBytes(bytes) }
            val row = samsung.copy(id = id, takenMs = taken, addedSeconds = taken / 1000, size = reportedSize)
            provider.images[id] = FixtureImage(row, file)
            return bytes
        }

        fun update(id: Long, transform: (ScreenshotRow) -> ScreenshotRow) {
            val image = provider.images.getValue(id)
            provider.images[id] = image.copy(row = transform(image.row))
        }

        suspend fun scan(afterMs: Long = 0, changedId: Long? = null, changedIds: Set<Long> = setOfNotNull(changedId)): Long {
            elapsed += afterMs
            return watcher.scan(changedIds) { active }
        }
    }
}
