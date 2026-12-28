package org.unisync.android.service

import android.content.ClipData
import android.content.Context
import android.content.Intent
import android.os.Looper
import androidx.compose.material3.SnackbarHostState
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.cancel
import kotlinx.coroutines.runBlocking
import org.json.JSONObject
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import org.unisync.android.clipboard.CaptureResult
import org.unisync.android.clipboard.clipboardManager
import org.unisync.android.nativebridge.OtpCaptureRequest
import org.unisync.android.nativebridge.OtpChannel
import org.unisync.android.nativebridge.UniSyncBridge
import org.unisync.android.otp.OtpCaptureCoordinator
import org.unisync.android.service.UniSyncForegroundService.EngineState
import org.unisync.android.ui.MainActivity
import org.unisync.android.ui.ShareCaptureModel
import org.unisync.android.ui.state.ClipActions
import org.unisync.android.ui.syncOffMessage
import org.unisync.android.ui.theme.UniSyncPrefs
import org.unisync.android.ui.theme.UniSyncPrefsState

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class StopStaysStoppedTest {
    private val context: Context get() = RuntimeEnvironment.getApplication()
    private val app get() = shadowOf(RuntimeEnvironment.getApplication())

    @Before
    fun setUp() {
        UniSyncForegroundService.resetLifecycleForTesting()
        assertTrue(UniSyncForegroundService.profileDirectory(context).mkdirs())
        UniSyncForegroundService.stop(context)
    }

    @After
    fun tearDown() {
        UniSyncForegroundService.resetLifecycleForTesting()
        UniSyncForegroundService.profileDirectory(context).deleteRecursively()
        UniSyncPrefs.prefs(context).edit().clear().commit()
    }

    @Test
    fun aCapturedMessageDoesNotRestartSync() = runBlocking {
        OtpCaptureCoordinator.capture(
            context,
            OtpCaptureRequest(
                rawText = "Your code is 123456",
                title = null,
                sender = null,
                appId = "sms",
                appName = "SMS",
                channel = OtpChannel.SMS,
                receivedAtMs = 1L
            )
        )
        assertNull(app.nextStartedService)
    }

    @Test
    fun sharingToUniSyncDoesNotRestartSync() {
        val model = ShareCaptureModel { _, _ -> error("Nothing may be captured while sync is off") }
        model.submit(context, Intent(Intent.ACTION_SEND).setType("text/plain").putExtra(Intent.EXTRA_TEXT, "hello"))
        repeat(200) {
            shadowOf(Looper.getMainLooper()).idle()
            if (model.outcome.value == null) Thread.sleep(10)
        }

        assertEquals(CaptureResult.SYNC_OFF, model.outcome.value?.problem)
        assertNull(app.nextStartedService)
        assertTrue(UniSyncForegroundService.isStoppedByUser(context))
    }

    @Test
    fun syncClipboardInTheAppDoesNotRestartSync() {
        clipboardManager(context).setPrimaryClip(ClipData.newPlainText("test", "hello"))
        val scope = CoroutineScope(Dispatchers.Main)
        ClipActions(context, scope, SnackbarHostState(), UniSyncPrefsState(context), { true }) { _, _ -> }.captureNow()
        shadowOf(Looper.getMainLooper()).idle()
        scope.cancel()

        assertNull(app.nextStartedService)
        assertTrue(UniSyncForegroundService.isStoppedByUser(context))
    }

    @Test
    fun openingTheAppDoesNotRestartSyncButStartDoes() {
        Robolectric.buildActivity(MainActivity::class.java).create().destroy()
        assertNull(app.nextStartedService)

        assertTrue(UniSyncForegroundService.start(context))
        assertNotNull(app.nextStartedService)
    }

    @Test
    fun theAppSaysWhySyncIsNotRunning() {
        assertEquals("Sync is off", syncOffMessage(EngineState.STOPPED, true, null))
        assertEquals("Sync couldn't start", syncOffMessage(EngineState.FAILED, false, null))
        assertEquals("No storage", syncOffMessage(EngineState.FAILED, false, "No storage"))
        assertNull(syncOffMessage(EngineState.STOPPED, false, null))
        assertNull(syncOffMessage(EngineState.READY, true, null))
    }

    @Test
    fun theEngineIsNotStartedWithoutSecureStorage() {
        val refused = UniSyncBridge.secureStorageFailure(JSONObject().put("ok", false).put("error", "no keystore"))
        assertEquals("Secure storage isn't available on this phone", refused?.getString("user_message"))
        assertEquals(false, refused?.getBoolean("ok"))
        assertNull(UniSyncBridge.secureStorageFailure(JSONObject().put("ok", true)))
    }
}
