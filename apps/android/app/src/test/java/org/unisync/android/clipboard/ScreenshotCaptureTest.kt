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
import kotlinx.coroutines.launch
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withTimeoutOrNull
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
                val row = arrayOf<Any>(samsung.id, samsung.name, samsung.folder, taken / 1000, taken, 128L, 8L)
                addRow(row.copyOf(columnCount))
            }
            override fun openFile(uri: Uri, mode: String): ParcelFileDescriptor? {
                opened.complete(uri.lastPathSegment)
                return null
            }
        }, MediaStore.AUTHORITY)
        val watcher = launch { watchScreenshots(context) { true } }
        try {
            assertEquals("42", withTimeoutOrNull(8_000) { opened.await() })
            assertEquals(4, queries)
        } finally {
            watcher.cancelAndJoin()
        }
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
    fun oldAndroidWithoutGenerationOrTakenDateSkipsAmbiguousRowsAtOptIn() {
        val row = samsung.copy(takenMs = 0, generation = 0)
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
