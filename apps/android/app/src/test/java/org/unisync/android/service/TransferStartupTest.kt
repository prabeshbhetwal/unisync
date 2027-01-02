package org.unisync.android.service

import android.content.Context
import android.os.Looper
import org.json.JSONObject
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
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
import org.robolectric.annotation.Implementation
import org.robolectric.annotation.Implements
import org.robolectric.shadows.ShadowLog
import org.robolectric.util.ReflectionHelpers
import org.unisync.android.clipboard.receivedFilesDirectory
import org.unisync.android.nativebridge.UniSyncBridge
import org.unisync.android.service.UniSyncForegroundService.EngineState
import org.unisync.android.ui.theme.UniSyncPrefs

@RunWith(RobolectricTestRunner::class)
@Config(
    sdk = [34],
    shadows = [TransferStartupTest.Bridge::class],
    instrumentedPackages = ["org.unisync.android.nativebridge"]
)
class TransferStartupTest {
    @Implements(UniSyncBridge::class, isInAndroidSdk = false)
    class Bridge {
        companion object {
            var reply: () -> JSONObject = { error("Unexpected transfer setup") }
            var request: Pair<Boolean, String?>? = null
            var stopped = false
        }

        @Implementation
        fun start(dataDir: String, deviceName: String, port: Int) = JSONObject().put("ok", true)

        @Implementation
        fun stop() { stopped = true }

        @Implementation
        fun configureTransfers(autoAccept: Boolean, downloadDir: String?): JSONObject {
            request = autoAccept to downloadDir
            return reply()
        }
    }

    private val context: Context get() = RuntimeEnvironment.getApplication()
    private lateinit var service: UniSyncForegroundService

    @Before
    fun setUp() {
        UniSyncForegroundService.resetLifecycleForTesting()
        UniSyncForegroundService.profileDirectory(context).mkdirs()
        UniSyncPrefs.setAutoAcceptTransfers(context, false)
        Bridge.request = null
        Bridge.stopped = false
        service = Robolectric.buildService(UniSyncForegroundService::class.java).get()
        ReflectionHelpers.setField(service, "promoted", true)
    }

    @After
    fun tearDown() {
        service.onDestroy()
        UniSyncForegroundService.resetLifecycleForTesting()
        UniSyncPrefs.prefs(context).edit().clear().commit()
    }

    private fun start(reply: () -> JSONObject): EngineState {
        Bridge.reply = reply
        service.onStartCommand(null, 0, 1)
        val limit = System.nanoTime() + 5_000_000_000L
        while (UniSyncForegroundService.engineState.value == EngineState.STARTING && System.nanoTime() < limit) {
            shadowOf(Looper.getMainLooper()).idle()
            Thread.sleep(5)
        }
        assertEquals(UniSyncPrefs.autoAcceptTransfers(context) to receivedFilesDirectory(context).absolutePath, Bridge.request)
        return UniSyncForegroundService.engineState.value
    }

    @Test
    fun rejectedSettingStopsStartupAndExplainsWhySyncIsOff() {
        assertEquals(EngineState.FAILED, start { JSONObject("""{"ok":false,"error":"unavailable"}""") })
        assertTrue(shadowOf(service).isStoppedBySelf)
        assertTrue(Bridge.stopped)
        assertEquals("Sync is off. Couldn't apply file transfer settings.", UniSyncForegroundService.startError)
        assertTrue(ShadowLog.getLogsForTag("UniSyncForegroundService").any { it.msg.contains("unavailable") })
        assertFalse(UniSyncPrefs.autoAcceptTransfers(context))
    }

    @Test
    fun missingAcknowledgementDoesNotMarkSyncReady() {
        assertEquals(EngineState.FAILED, start { JSONObject("""{"ok":true,"data":{}}""") })
    }

    @Test
    fun bridgeFailureDoesNotMarkSyncReady() {
        assertEquals(EngineState.FAILED, start { error("Native transfer service unavailable") })
        assertTrue(ShadowLog.getLogsForTag("UniSyncForegroundService").any {
            it.throwable?.message == "Native transfer service unavailable"
        })
    }

    @Test
    fun acknowledgedSettingAllowsStartup() {
        UniSyncPrefs.setAutoAcceptTransfers(context, true)
        assertEquals(EngineState.READY, start { JSONObject("""{"ok":true,"data":{"updated":true}}""") })
        assertFalse(Bridge.stopped)
        assertNull(UniSyncForegroundService.startError)
    }
}
