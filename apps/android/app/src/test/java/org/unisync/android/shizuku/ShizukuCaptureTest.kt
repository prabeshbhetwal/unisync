package org.unisync.android.shizuku

import android.content.ClipData
import android.content.ComponentName
import android.content.Context
import android.content.Intent
import android.content.ServiceConnection
import android.net.Uri
import android.os.Looper
import android.os.ParcelFileDescriptor
import android.os.PersistableBundle
import android.os.Process
import android.os.SystemClock
import android.system.ErrnoException
import android.system.OsConstants
import java.io.File
import java.time.Duration
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicInteger
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.runBlocking
import org.junit.After
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import org.robolectric.shadows.ShadowBinder
import org.robolectric.util.ReflectionHelpers
import org.unisync.android.BuildConfig
import org.unisync.android.clipboard.CaptureResult
import org.unisync.android.clipboard.ClipboardCapture
import org.unisync.android.clipboard.MAX_IMAGE_BYTES
import org.unisync.android.clipboard.OWN_CLIP_EXTRA
import org.unisync.android.clipboard.SENSITIVE_EXTRA
import org.unisync.android.clipboard.ZeroTimestampTracker
import org.unisync.android.clipboard.desktopImageMimeForFile
import org.unisync.android.clipboard.writeTextClip
import org.unisync.android.service.UniSyncForegroundService
import org.unisync.android.shizuku.bridge.IClipboardBridge
import org.unisync.android.shizuku.bridge.IClipboardCallback
import org.unisync.android.ui.theme.UniSyncPrefs
import org.unisync.android.ui.theme.UniSyncPrefsState

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class ShizukuCaptureTest {
    private val context: Context get() = RuntimeEnvironment.getApplication()
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main)
    private val status = MutableStateFlow(ShizukuStatus.OFF)
    private val manager = FakeManager()
    private lateinit var prefs: UniSyncPrefsState
    private lateinit var monitor: ShizukuCapture
    private var ready = true

    private class FakeManager : ShizukuAccess {
        @Volatile var result = ShizukuStatus.UNAVAILABLE
        var requests = 0
        var checks = 0
        val connected = mutableListOf<ServiceConnection>()
        val detached = mutableListOf<ServiceConnection>()
        override fun preflight(): ShizukuStatus { checks++; return result }
        override fun requestPermission() { requests++ }
        override fun bind(connection: ServiceConnection) { connected.add(connection) }
        override fun unbind(connection: ServiceConnection) { detached.add(connection) }
    }

    private class FakeBridge(private val onStart: () -> Boolean = { true }) : IClipboardBridge.Stub() {
        lateinit var listener: IClipboardCallback
        val stops = AtomicInteger()
        override fun start(callback: IClipboardCallback): Boolean {
            listener = callback
            return onStart()
        }
        override fun stop(callback: IClipboardCallback) {
            if (listener == callback) stops.incrementAndGet()
        }
        override fun destroy() = Unit
    }

    private fun connect(bridge: FakeBridge) {
        manager.result = ShizukuStatus.CONNECTING
        prefs.updateShizukuCapture(true)
        monitor.start()
        manager.connected.single().onServiceConnected(ComponentName(context, "Fake"), bridge)
        shadowOf(Looper.getMainLooper()).idle()
    }

    private fun awaitStatus(expected: ShizukuStatus) {
        val deadline = System.nanoTime() + TimeUnit.SECONDS.toNanos(5)
        while (status.value != expected && System.nanoTime() < deadline) {
            shadowOf(Looper.getMainLooper()).idle()
            Thread.sleep(2)
        }
        assertEquals(expected, status.value)
    }

    @Before
    fun setUp() {
        UniSyncPrefs.prefs(context).edit().clear().commit()
        prefs = UniSyncPrefsState(context)
        monitor = ShizukuCapture(context, scope, status, { ready }, manager)
    }

    @After
    fun tearDown() {
        monitor.close()
        scope.cancel()
    }

    @Test
    fun activeSessionChecksRevocationOnEachNewCopyAndRejectsLateEvents() {
        val bridge = FakeBridge()
        connect(bridge)
        awaitStatus(ShizukuStatus.ACTIVE)
        manager.result = ShizukuStatus.DENIED
        ShadowBinder.setCallingUid(Process.SHELL_UID)
        bridge.listener.onClip(ClipData.newPlainText(null, "revoked"), 123, null)
        awaitStatus(ShizukuStatus.DENIED)
        assertEquals(1, bridge.stops.get())
        assertEquals(manager.connected, manager.detached)
        monitor.pauseForLock()
        assertEquals(ShizukuStatus.DENIED, status.value)
        val file = File(context.cacheDir, "stale").apply { writeText("stale") }
        val image = ParcelFileDescriptor.open(file, ParcelFileDescriptor.MODE_READ_ONLY)
        val descriptor = image.fileDescriptor
        bridge.listener.onClip(ClipData.newRawUri(null, Uri.parse("content://gallery/1")), 124, image)
        assertFalse(descriptor.valid())
    }

    @Test
    fun slowStartCompletingAfterDisconnectStopsAgainAndDropsQueuedImages() {
        val starting = CountDownLatch(1)
        val finish = CountDownLatch(1)
        val bridge = FakeBridge {
            starting.countDown()
            finish.await(5, TimeUnit.SECONDS)
        }
        connect(bridge)
        try {
            assertTrue(starting.await(5, TimeUnit.SECONDS))
            val file = File(context.cacheDir, "queued").apply { writeText("queued") }
            fun send(): java.io.FileDescriptor {
                val image = ParcelFileDescriptor.open(file, ParcelFileDescriptor.MODE_READ_ONLY)
                val descriptor = image.fileDescriptor
                bridge.listener.onClip(ClipData.newRawUri(null, Uri.parse("content://gallery/1")), 0, image)
                return descriptor
            }
            ShadowBinder.setCallingUid(Process.myUid())
            assertFalse(send().valid())
            ShadowBinder.setCallingUid(Process.SHELL_UID)
            val images = List(9) { send() }
            assertFalse(images.first().valid())
            assertTrue(images.last().valid())
            monitor.pauseForLock()
            assertTrue(images.none { it.valid() })
            assertEquals(1, bridge.stops.get())
        } finally {
            finish.countDown()
        }
        val deadline = System.nanoTime() + TimeUnit.SECONDS.toNanos(5)
        while (bridge.stops.get() < 2 && System.nanoTime() < deadline) Thread.sleep(2)
        assertEquals(2, bridge.stops.get())
        assertEquals(ShizukuStatus.PAUSED, status.value)
    }

    @Test
    fun retriesFailedStartsAndDisconnectsWithABound() {
        connect(FakeBridge { false })
        awaitStatus(ShizukuStatus.ERROR)
        val main = shadowOf(Looper.getMainLooper())
        for (attempt in 0..2) {
            main.idleFor(Duration.ofSeconds(1L shl attempt))
            assertEquals(attempt + 2, manager.connected.size)
            manager.connected.last().onServiceDisconnected(ComponentName(context, "Fake"))
            main.idle()
        }
        main.idleFor(Duration.ofSeconds(30))
        assertEquals(4, manager.connected.size)
        assertEquals(ShizukuStatus.ERROR, status.value)
        assertEquals(manager.connected, manager.detached)
    }

    @Test
    fun pipePollingBoundsWaitAndChecksCancellationAfterInterrupts() {
        var attempts = 0
        val start = SystemClock.elapsedRealtime()
        assertFalse(awaitPipe(start + 15_000, { attempts < 3 }) { ms ->
            assertEquals(250, ms)
            if (++attempts == 1) throw ErrnoException("poll", OsConstants.EINTR)
            SystemClock.sleep(ms.toLong())
            0
        })
        assertEquals(3, attempts)
        assertFalse(awaitPipe(SystemClock.elapsedRealtime() + 45, { true }) { ms ->
            assertEquals(45, ms)
            SystemClock.sleep(ms.toLong())
            0
        })
    }

    @Test
    fun explicitOptInAndPermissionAreIndependentAndRevocable() {
        assertFalse(prefs.shizukuCapture)
        manager.result = ShizukuStatus.NEEDS_PERMISSION
        monitor.start()
        monitor.refresh(requestPermission = true)
        assertEquals(0, manager.checks)
        prefs.updateShizukuCapture(true)
        assertTrue(UniSyncPrefsState(context).shizukuCapture)
        monitor.refresh()
        assertEquals(ShizukuStatus.NEEDS_PERMISSION, status.value)
        assertEquals(0, manager.requests)
        monitor.refresh(requestPermission = true)
        assertEquals(1, manager.requests)
        manager.result = ShizukuStatus.DENIED
        monitor.refresh(requestPermission = true)
        assertEquals(ShizukuStatus.DENIED, status.value)
        assertEquals(1, manager.requests)
        manager.result = ShizukuStatus.CONNECTING
        monitor.refresh()
        monitor.refresh()
        assertEquals(1, manager.connected.size)
        prefs.updateShizukuCapture(false)
        monitor.refresh()
        assertEquals(ShizukuStatus.OFF, status.value)
        assertEquals(manager.connected, manager.detached)
    }

    @Test
    fun disconnectAndLateCallbacksNeverReactivateAfterStop() {
        prefs.updateShizukuCapture(true)
        monitor.start()
        assertEquals(ShizukuStatus.UNAVAILABLE, status.value)
        manager.result = ShizukuStatus.CONNECTING
        monitor.refresh()
        val first = manager.connected.single()
        manager.result = ShizukuStatus.UNAVAILABLE
        monitor.refresh()
        assertEquals(listOf(first), manager.detached)
        assertEquals(ShizukuStatus.UNAVAILABLE, status.value)
        manager.result = ShizukuStatus.CONNECTING
        monitor.refresh()
        val second = manager.connected.last()
        assertNotEquals(first, second)
        val name = ComponentName(context, "Fake")
        first.onServiceDisconnected(name)
        assertEquals(ShizukuStatus.CONNECTING, status.value)
        monitor.close()
        second.onServiceDisconnected(name)
        monitor.refresh()
        assertEquals(ShizukuStatus.PAUSED, status.value)
        assertEquals(manager.connected, manager.detached)
        assertEquals(2, manager.connected.size)
    }

    @Test
    fun lockingEndsTheSessionAndUnlockStartsANewOne() {
        manager.result = ShizukuStatus.CONNECTING
        prefs.updateShizukuCapture(true)
        monitor.start()
        val original = manager.connected.single()
        monitor.pauseForLock()
        assertEquals(ShizukuStatus.PAUSED, status.value)
        assertEquals(original, manager.detached.single())
        monitor.refresh()
        assertEquals(2, manager.connected.size)
        assertNotEquals(original, manager.connected.last())
    }

    @Test
    fun globalSwitchEngineAndTimeoutGateRegistration() {
        manager.result = ShizukuStatus.CONNECTING
        prefs.updateShizukuCapture(true)
        prefs.updateAutomaticClipboardSync(false)
        monitor.start()
        assertEquals(ShizukuStatus.PAUSED, status.value)
        prefs.updateAutomaticClipboardSync(true)
        ready = false
        monitor.refresh()
        assertTrue(manager.connected.isEmpty())
        ready = true
        monitor.refresh()
        assertEquals(ShizukuStatus.CONNECTING, status.value)
        shadowOf(Looper.getMainLooper()).idleFor(Duration.ofSeconds(13))
        assertEquals(ShizukuStatus.ERROR, status.value)
        assertEquals(manager.connected, manager.detached)
        monitor.refresh()
        prefs.updateAutomaticClipboardSync(false)
        monitor.refresh()
        assertEquals(ShizukuStatus.PAUSED, status.value)
        assertEquals(manager.connected, manager.detached)
    }

    @Test
    @Config(sdk = [30])
    fun olderAndroidDoesNotBindEvenWithRestoredPrefs() {
        prefs.updateShizukuCapture(true)
        manager.result = ShizukuStatus.CONNECTING
        monitor.start()
        assertFalse(shizukuSupported(context))
        assertTrue(manager.connected.isEmpty())
    }

    @Test
    fun strippedOwnAndSensitiveMarkersCannotImmediatelyEchoBackFromSamsungClipboard() {
        prefs.updateShizukuCapture(true)
        context.writeTextClip("Test", "synthetic code", sensitive = true)
        val stripped = ClipData.newPlainText(null, "synthetic code")
        assertNull(bridgePayload(context, stripped, false))
        SystemClock.sleep(3_100)
        assertEquals("synthetic code", bridgePayload(context, stripped, false)?.text?.single()?.text)
    }

    @Test
    fun filtersSensitiveOwnedAndUnexpectedItemsBeforeImport() {
        val text = ClipData.newPlainText("value", "example")
        assertEquals("example", bridgePayload(context, text, false)?.text?.single()?.text)
        assertNull(bridgePayload(context, text, true))
        for (flag in listOf(SENSITIVE_EXTRA, OWN_CLIP_EXTRA)) {
            text.description.extras = PersistableBundle().apply { putBoolean(flag, true) }
            assertNull(bridgePayload(context, text, false))
        }
        assertNull(bridgePayload(context, ClipData.newIntent("Other", Intent()), false))
        val gallery = ClipData.newRawUri("Gallery", Uri.parse("content://gallery/photo"))
        assertNull(bridgePayload(context, gallery, false))
        assertEquals(1, bridgePayload(context, gallery, true)?.attachments?.size)
        for (uri in listOf("file:///private", "content://${BuildConfig.APPLICATION_ID}.fileprovider/private")) {
            assertNull(bridgePayload(context, ClipData.newRawUri("Other", Uri.parse(uri)), true))
        }
    }

    @Test
    fun descriptorImportUsesSharedDeduplicationWithoutResolvingTheGalleryUri() = runBlocking {
        val clip = ClipData.newRawUri("Gallery", Uri.parse("content://unregistered.gallery/123"))
        val file = File(context.cacheDir, "photo")
        val bytes = byteArrayOf(-1, -40, -1, -32).copyOf(457 * 1024)
        val hash = requireNotNull(stageBridgeImage(bytes.inputStream(), file) { true })
        val payload = requireNotNull(bridgePayload(context, clip, true))
        ClipboardCapture.recordCaptured(context, 0L, payload.contentHash)
        assertFalse(ClipboardCapture.alreadyCapturedPayload(context, payload, hash))
        ClipboardCapture.recordCaptured(context, 0L, payload.contentHash, hash)
        assertTrue(ClipboardCapture.alreadyCapturedPayload(context, payload))
        assertFalse(ClipboardCapture.alreadyCapturedPayload(context, payload, "different image"))
        val engine = ReflectionHelpers.getStaticField<MutableStateFlow<UniSyncForegroundService.EngineState>>(
            UniSyncForegroundService::class.java, "mutableEngineState"
        )
        engine.value = UniSyncForegroundService.EngineState.READY
        try {
            fun descriptor() = ParcelFileDescriptor.open(file, ParcelFileDescriptor.MODE_READ_ONLY)
            descriptor().use {
                assertEquals(CaptureResult.ALREADY_CAPTURED, captureBridgeClip(context, clip, it) { true })
            }
            assertTrue(ZeroTimestampTracker.firstObservedMs(context, payload.contentHash, recordIfMissing = false) != null)
            descriptor().use {
                assertEquals(CaptureResult.PAUSED, captureBridgeClip(context, clip, it, authorizeImport = { false }) { true })
            }
            file.writeText("invalid image")
            descriptor().use {
                assertEquals(CaptureResult.UNREADABLE, captureBridgeClip(context, clip, it) { true })
            }
            assertFalse(context.cacheDir.listFiles().orEmpty().any { it.name.startsWith("shizuku-") })
        } finally {
            ClipboardCapture.resetCacheForTesting()
            UniSyncForegroundService.resetLifecycleForTesting()
        }
    }

    @Test
    fun boundedTransferChecksContentAndDistinguishesReusedUris() {
        val file = File(context.cacheDir, "image")
        val data = byteArrayOf(-1, -40, -1, -32).copyOf(457 * 1024)
        val first = stageBridgeImage(data.inputStream(), file) { true }
        assertArrayEquals(data, file.readBytes())
        assertEquals("image/jpeg", desktopImageMimeForFile(file))
        data[data.lastIndex] = 1
        assertNotEquals(first, stageBridgeImage(data.inputStream(), file) { true })
        assertNull(stageBridgeImage(data.inputStream(), file) { false })
        assertNull(stageBridgeImage(ByteArray(MAX_IMAGE_BYTES.toInt() + 1).inputStream(), file) { true })
        assertTrue(file.length() <= MAX_IMAGE_BYTES)
        stageBridgeImage("random text".byteInputStream(), file) { true }
        assertNull(desktopImageMimeForFile(file))
    }
}
