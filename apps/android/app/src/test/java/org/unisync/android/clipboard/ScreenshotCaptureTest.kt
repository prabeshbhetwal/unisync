package org.unisync.android.clipboard

import android.Manifest
import android.content.Context
import android.database.MatrixCursor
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
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import org.unisync.android.ui.screens.ScreenshotSettings
import org.unisync.android.ui.theme.UniSyncPrefs
import org.unisync.android.ui.theme.UniSyncPrefsState

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class ScreenshotCaptureTest {
    @get:Rule val compose = createComposeRule()
    private val context: Context get() = RuntimeEnvironment.getApplication()
    private val now = 1_800_000_000_123L
    private val samsung = ScreenshotRow(
        42, "Screenshot_20261230_164247_UniSync.jpg", "Screenshots", now / 1000, now, 259_400, 8
    )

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
            writeBytes(byteArrayOf(-1, -40, -1) + ByteArray(125))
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
                addRow(arrayOf<Any>(41, samsung.name, samsung.folder, whileLocked / 1000, whileLocked, 128L, 7L).copyOf(columnCount))
                if (queries < publishedOnQuery) return@apply
                val row = arrayOf<Any>(samsung.id, samsung.name, samsung.folder, taken / 1000, taken, 128L, 8L)
                addRow(row.copyOf(columnCount))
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
                save = { bytes, mime, share ->
                    saves++
                    assertEquals("image/jpeg", mime)
                    assertTrue(bytes.contentEquals(file.readBytes()))
                    saved.complete(share)
                    JSONObject().put("ok", true).put("data", JSONObject().put("id", "synthetic"))
                }
            ) { true }
        }
        try {
            assertEquals(Unit, withTimeoutOrNull(2_000) { waiting.await() })
            assertEquals(0, queries)
            locked = false
            assertEquals(false, withTimeoutOrNull(8_000) { saved.await() })
            assertEquals(publishedOnQuery, queries)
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
    fun onlyNewCompletedScreenshotsAreImportedOnceEvenWithRepeatedNotifications() {
        val window = ScreenshotWindow(now - 50, 7)
        assertTrue(window.accepts(samsung, now))
        assertFalse(window.accepts(samsung.copy(generation = 7), now))
        assertFalse(window.accepts(samsung.copy(takenMs = now - 10_000), now))
        assertFalse(window.accepts(samsung.copy(takenMs = now + 10_000), now))
        assertFalse(window.accepts(samsung.copy(addedSeconds = now / 1000 + 1), now))
        assertFalse(window.accepts(samsung.copy(folder = "Downloads"), now))
        assertFalse(window.accepts(samsung.copy(name = "IMG_123.png"), now))
        assertFalse(window.accepts(samsung.copy(size = 0), now))
        assertFalse(window.accepts(samsung.copy(size = MAX_IMAGE_BYTES + 1), now))
        assertFalse(window.accepts(samsung, now + 61_000))
        window.saved(samsung)
        assertFalse(window.accepts(samsung, now + 1))
        assertTrue(window.accepts(samsung.copy(id = 43, name = "Screenshot_20261230-164248.png"), now + 1))
    }

    @Test
    fun missingTakenDateNeedsAValidCaptureTimeEvenWhenInsertionWasAfterUnlock() {
        val name = java.time.Instant.ofEpochMilli(now).atZone(java.time.ZoneId.systemDefault())
            .format(java.time.format.DateTimeFormatter.ofPattern("'Screenshot_'yyyyMMdd-HHmmss'.png'", java.util.Locale.ROOT))
        val row = samsung.copy(takenMs = 0, name = name)
        val late = row.copy(addedSeconds = now / 1000 + 5)
        assertTrue(ScreenshotWindow(now - 1_500, 8, now).accepts(row, now))
        assertTrue(ScreenshotWindow(now - 1_500, 7).accepts(late, now + 5_000))
        assertTrue(late.canReplaceCopy(now - 1_500))
        assertFalse(late.canReplaceCopy(now + 100))
        assertFalse(late.copy(name = "Screenshot_no_date.png").canReplaceCopy(0))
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
}
