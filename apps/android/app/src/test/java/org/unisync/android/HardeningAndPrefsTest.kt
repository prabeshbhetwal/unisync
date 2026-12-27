package org.unisync.android

import android.content.ClipData
import android.content.ClipboardManager
import android.content.ContentProvider
import android.content.ContentValues
import android.content.Context
import android.content.Intent
import android.content.pm.ProviderInfo
import android.database.MatrixCursor
import android.net.Uri
import android.os.Looper
import android.os.ParcelFileDescriptor
import android.provider.OpenableColumns
import kotlinx.coroutines.runBlocking
import org.json.JSONObject
import org.junit.After
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotEquals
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
import org.robolectric.shadows.ShadowContentResolver
import org.robolectric.util.ReflectionHelpers
import org.unisync.android.clipboard.CaptureResult
import org.unisync.android.clipboard.ClipboardCapture
import org.unisync.android.clipboard.ClipboardFiles
import org.unisync.android.clipboard.SendStageManager
import org.unisync.android.clipboard.ZeroTimestampTracker
import org.unisync.android.clipboard.applyIncomingClipboard
import org.unisync.android.clipboard.clipboardManager
import org.unisync.android.clipboard.computeClipHash
import org.unisync.android.clipboard.shouldSkipCapture
import org.unisync.android.nativebridge.FileTransfer
import org.unisync.android.nativebridge.PasteItem
import org.unisync.android.nativebridge.UniSyncBridge
import org.unisync.android.security.AndroidKeystoreVault
import org.unisync.android.security.VaultKeyProvider
import org.unisync.android.service.BootReceiver
import org.unisync.android.service.UniSyncForegroundService
import org.unisync.android.ui.AppTab
import org.unisync.android.ui.ClipboardGrabActivity
import org.unisync.android.ui.components.UniSyncIcons
import org.unisync.android.ui.state.parseColorClip
import org.unisync.android.ui.theme.UniSyncPrefs
import org.unisync.android.ui.theme.UniSyncPrefsState
import org.unisync.android.ui.theme.defaultDeviceName
import java.io.File
import java.security.GeneralSecurityException
import java.util.concurrent.TimeUnit
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class HardeningAndPrefsTest {
    private val context: Context get() = RuntimeEnvironment.getApplication()
    private val clipboard: ClipboardManager get() = clipboardManager(context)

    private class InMemoryAesKeyProvider : VaultKeyProvider {
        private val keys = HashMap<String, SecretKey>()
        override fun getOrCreateKey(alias: String): SecretKey = keys.getOrPut(alias) {
            KeyGenerator.getInstance("AES").apply { init(256) }.generateKey()
        }

        override fun hasKey(alias: String): Boolean = keys.containsKey(alias)
        override fun deleteKey(alias: String) {
            keys.remove(alias)
        }
    }

    @Before
    fun setUp() {
        UniSyncForegroundService.resetLifecycleForTesting()
        AndroidKeystoreVault.setKeyProviderForTesting(InMemoryAesKeyProvider())
        ClipboardCapture.resetCacheForTesting()
        ClipboardGrabActivity.focusTimeoutMs = ClipboardGrabActivity.DEFAULT_FOCUS_TIMEOUT_MS
    }

    @After
    fun tearDown() {
        UniSyncForegroundService.resetLifecycleForTesting()
        AndroidKeystoreVault.resetKeyProviderForTesting()
        ClipboardCapture.resetCacheForTesting()
        ClipboardGrabActivity.focusTimeoutMs = ClipboardGrabActivity.DEFAULT_FOCUS_TIMEOUT_MS
        UniSyncForegroundService.profileDirectory(context).deleteRecursively()
        context.cacheDir.listFiles()?.forEach { it.deleteRecursively() }
        UniSyncPrefs.prefs(context).edit().clear().commit()
    }

    @Test
    fun keystoreVaultEncryptsDecryptsAndRejectsTampering() {
        assertFalse(AndroidKeystoreVault.hasKey())

        val payloads = listOf(
            ByteArray(0),
            "top-secret-relay-token".toByteArray(),
            ByteArray(64 * 1024) { (it % 251).toByte() }
        )
        for (plain in payloads) {
            val encA = AndroidKeystoreVault.encrypt(plain)
            val encB = AndroidKeystoreVault.encrypt(plain)
            assertEquals(0x01.toByte(), encA[0])
            // Random 12-byte IV must differ between encryptions.
            assertFalse(encA.copyOfRange(1, 13).contentEquals(encB.copyOfRange(1, 13)))
            assertArrayEquals(plain, AndroidKeystoreVault.decrypt(encA))
            assertArrayEquals(plain, AndroidKeystoreVault.decrypt(encB))
            // JNI protect/unprotect aliases roundtrip cleanly too
            val protectedBlob = AndroidKeystoreVault.protect(plain)
            assertArrayEquals(plain, AndroidKeystoreVault.unprotect(protectedBlob))
        }
        assertTrue(AndroidKeystoreVault.hasKey())

        // Tamper 1 bit in ciphertext/tag -> must throw GeneralSecurityException.
        val blob = AndroidKeystoreVault.encrypt("integrity-check".toByteArray())
        val tampered = blob.copyOf().also { it[it.lastIndex] = (it[it.lastIndex].toInt() xor 0x01).toByte() }
        val tamperThrew = runCatching { AndroidKeystoreVault.decrypt(tampered) }.exceptionOrNull()
        assertTrue(tamperThrew is GeneralSecurityException)

        // Bad version byte -> must throw GeneralSecurityException.
        val badVer = blob.copyOf().also { it[0] = 0x02 }
        assertTrue(runCatching { AndroidKeystoreVault.decrypt(badVer) }.exceptionOrNull() is GeneralSecurityException)

        // Truncated payload -> must throw GeneralSecurityException.
        assertTrue(runCatching { AndroidKeystoreVault.decrypt(ByteArray(10)) }.exceptionOrNull() is GeneralSecurityException)

        // UTF-8 string helper roundtrip
        val encoded = AndroidKeystoreVault.encryptString("relay-tok-🔐-123")
        assertFalse(encoded.contains("relay-tok"))
        assertEquals("relay-tok-🔐-123", AndroidKeystoreVault.decryptString(encoded))

        AndroidKeystoreVault.deleteKey()
        assertFalse(AndroidKeystoreVault.hasKey())
    }

    @Test
    fun prefsPersistEncryptedRelayTokenAutoAcceptAndDeduplicatedDeviceName() {
        val state = UniSyncPrefsState(context)
        assertTrue(state.autoAcceptTransfers)
        assertFalse(state.relayActive)
        assertFalse(state.hasRelayToken)

        state.updateRelayUrl("https://relay.example.dev")
        assertTrue(state.updateRelayToken("s3cr3t-token-value"))
        state.updateRelayActive(true)
        state.updateAutoAcceptTransfers(false)

        // Raw SharedPreferences must NOT contain plaintext token.
        val rawStored = UniSyncPrefs.prefs(context).getString(UniSyncPrefs.KEY_RELAY_TOKEN_ENC, "").orEmpty()
        assertTrue(rawStored.isNotEmpty())
        assertFalse(rawStored.contains("s3cr3t-token-value"))

        val reloaded = UniSyncPrefsState(context)
        assertEquals("https://relay.example.dev", reloaded.relayUrl)
        assertTrue(reloaded.relayActive)
        assertTrue(reloaded.hasRelayToken)
        assertEquals("s3cr3t-token-value", reloaded.readRelayToken())
        assertFalse(reloaded.autoAcceptTransfers)

        // Clearing URL clears active flag.
        reloaded.updateRelayUrl("")
        reloaded.updateRelayActive(true)
        assertFalse(reloaded.relayActive)

        // Clearing token removes encrypted value.
        assertTrue(reloaded.updateRelayToken(""))
        assertFalse(reloaded.hasRelayToken)
        assertEquals("", reloaded.readRelayToken())

        // Manufacturer prefix deduplication
        assertEquals("Google Pixel 9", defaultDeviceName("Google", "Google Pixel 9"))
        assertEquals("Samsung Galaxy S24", defaultDeviceName("samsung", "Samsung Galaxy S24"))
        assertEquals("Samsung SM-S928B", defaultDeviceName("samsung", "SM-S928B"))
        assertEquals("Pixel 9", defaultDeviceName("", "Pixel 9"))
        assertEquals("Android device", defaultDeviceName("", ""))

        reloaded.updateDeviceName("Prabesh Pixel 9")
        assertEquals("Prabesh Pixel 9", UniSyncPrefs.deviceName(context))
    }

    @Test
    fun coldStartPersistedTimestampPreventsReReadingAlreadyCapturedClip() {
        clipboard.setPrimaryClip(ClipData.newPlainText("Browser", "Already synced text"))
        setClipTimestamp(999_001L)

        val firstRead = ClipboardCapture.read(context)
        val payload = requireNotNull(firstRead.first)
        assertEquals(999_001L, payload.timestamp)
        ClipboardCapture.recordCaptured(context, payload.timestamp, payload.contentHash)

        // Simulate cold process restart by wiping in-memory LRU cache.
        ClipboardCapture.resetCacheForTesting()

        val afterRestart = ClipboardCapture.read(context)
        assertNull(afterRestart.first)
        assertEquals(CaptureResult.ALREADY_CAPTURED, afterRestart.second)
    }

    @Test
    fun samsungZeroTimestampAllowsRemotePasteAndPreservesNewerBackgroundCopy() {
        // Case 1: Samsung One UI reports timestamp == 0; existing clip observed at t=100, remote arrives at revision=200.
        clipboard.setPrimaryClip(ClipData.newPlainText("Samsung Notes", "Old local clip"))
        setClipTimestamp(0L)
        val oldHash = computeClipHash(requireNotNull(clipboard.primaryClip))
        ZeroTimestampTracker.observeIfNew(context, oldHash, nowMs = 100L)

        context.applyIncomingClipboard(
            item = textItem("remote-1", "From PraBookPro", createdMs = 200L),
            revision = 200L,
            allowEmptyClipboard = false,
            nowMs = 210L
        )
        assertEquals("From PraBookPro", clipboard.primaryClip?.getItemAt(0)?.text)
        assertTrue(requireNotNull(clipboard.primaryClipDescription).shouldSkipCapture())

        // Case 2: Immediate arrival while focused (allowEmptyClipboard = true) with unseen timestamp == 0 clip still applies.
        clipboard.setPrimaryClip(ClipData.newPlainText("Samsung Notes", "Previous local clip"))
        setClipTimestamp(0L)
        context.applyIncomingClipboard(
            item = textItem("remote-2", "Immediate remote", createdMs = 300L),
            revision = 300L,
            allowEmptyClipboard = true,
            nowMs = 300L
        )
        assertEquals("Immediate remote", clipboard.primaryClip?.getItemAt(0)?.text)

        // Case 3: Deferred arrival while backgrounded (allowEmptyClipboard = false) must preserve a brand-new Samsung copy.
        clipboard.setPrimaryClip(ClipData.newPlainText("Samsung Notes", "Fresh user copy while away"))
        setClipTimestamp(0L)
        context.applyIncomingClipboard(
            item = textItem("remote-3", "Older deferred remote", createdMs = 350L),
            revision = 350L,
            allowEmptyClipboard = false,
            nowMs = 400L
        )
        assertEquals("Fresh user copy while away", clipboard.primaryClip?.getItemAt(0)?.text)
    }

    @Test
    fun samsungZeroTimestampCaptureDeduplicatesIdenticalClipUntilContentChanges() {
        clipboard.setPrimaryClip(ClipData.newPlainText("Samsung", "Repeat zero-ts"))
        setClipTimestamp(0L)

        val first = ClipboardCapture.read(context)
        val payload = requireNotNull(first.first)
        ClipboardCapture.recordCaptured(context, 0L, payload.contentHash)

        // Same content with timestamp == 0 returns ALREADY_CAPTURED.
        val dup = ClipboardCapture.read(context)
        assertNull(dup.first)
        assertEquals(CaptureResult.ALREADY_CAPTURED, dup.second)

        // New content with timestamp == 0 reads cleanly.
        clipboard.setPrimaryClip(ClipData.newPlainText("Samsung", "Different zero-ts"))
        setClipTimestamp(0L)
        val fresh = ClipboardCapture.read(context)
        assertEquals("Different zero-ts", fresh.first?.text?.single()?.text)
    }

    @Test
    fun clipboardGrabActivityFinishesAutomaticallyWhenFocusNeverArrives() {
        assertTrue(UniSyncForegroundService.profileDirectory(context).mkdirs())
        ClipboardGrabActivity.focusTimeoutMs = 50L

        val controller = Robolectric.buildActivity(ClipboardGrabActivity::class.java)
            .create().start().resume().visible()
        assertFalse(controller.get().isFinishing)

        shadowOf(Looper.getMainLooper()).idleFor(100, TimeUnit.MILLISECONDS)
        assertTrue(controller.get().isFinishing)
    }

    @Test
    fun materializedCachePrunesOnlyUnavailableClipFolders() = runBlocking {
        val root = File(context.cacheDir, "clipboard-items")
        fun stage(name: String) = File(root, "$name/sub/file").apply {
            parentFile?.mkdirs()
            writeText("fixture")
        }
        val allowed = java.util.UUID.randomUUID().toString()
        val kept = stage(allowed)
        val hidden = stage(java.util.UUID.randomUUID().toString())
        val inbox = stage("team")
        ClipboardFiles.pruneUnavailable(context) { it == allowed }
        assertTrue(kept.exists())
        assertTrue(inbox.exists())
        assertFalse(hidden.exists())
    }

    @Test
    fun sendStageManagerIsolatesDeduplicatesAndCleansUpSafely() = runBlocking {
        val srcA = File(context.cacheDir, "in-a").apply { writeText("alpha") }
        val srcB = File(context.cacheDir, "in-b").apply { writeText("beta") }
        val provider = object : ContentProvider() {
            override fun onCreate() = true
            override fun query(
                uri: Uri, projection: Array<out String>?, selection: String?,
                selectionArgs: Array<out String>?, sortOrder: String?
            ) = MatrixCursor(arrayOf(OpenableColumns.DISPLAY_NAME)).apply { addRow(arrayOf("report.pdf")) }
            override fun getType(uri: Uri) = "application/pdf"
            override fun insert(uri: Uri, values: ContentValues?): Uri? = null
            override fun delete(uri: Uri, selection: String?, selectionArgs: Array<out String>?) = 0
            override fun update(uri: Uri, values: ContentValues?, selection: String?, selectionArgs: Array<out String>?) = 0
            override fun openFile(uri: Uri, mode: String): ParcelFileDescriptor = when (uri.lastPathSegment) {
                "a" -> ParcelFileDescriptor.open(srcA, ParcelFileDescriptor.MODE_READ_ONLY)
                "b" -> ParcelFileDescriptor.open(srcB, ParcelFileDescriptor.MODE_READ_ONLY)
                else -> throw java.io.FileNotFoundException("missing")
            }
        }
        provider.attachInfo(context, ProviderInfo().apply {
            authority = "stagefixtures"
            packageName = context.packageName
            applicationInfo = context.applicationInfo
            exported = true
        })
        ShadowContentResolver.registerProviderInternal("stagefixtures", provider)

        val result = SendStageManager.stageUris(
            context,
            listOf(
                Uri.parse("content://stagefixtures/a"),
                Uri.parse("content://stagefixtures/b"),
                Uri.parse("content://stagefixtures/missing")
            )
        )
        assertEquals(2, result.stagedPaths.size)
        assertEquals(1, result.failedCount)
        assertEquals(listOf("report.pdf", "report (2).pdf"), result.stagedPaths.map { File(it).name })
        assertTrue(result.stageDir.parentFile?.name == "send-stage")

        SendStageManager.bindOrDiscard(result.stageDir, mapOf("tx-1" to "p1"))
        assertTrue(SendStageManager.hasActiveStaging())

        // Create a recent APK in updates/ and a disposable clipboard cache file.
        val clipCache = File(context.cacheDir, "clipboard-items/temp.txt").apply {
            parentFile?.mkdirs()
            writeText("cached")
        }
        val apkUpdate = File(context.cacheDir, "updates/unisync.apk").apply {
            parentFile?.mkdirs()
            writeText("apk-bytes")
        }

        // Clearing temporary files must keep active send-stage AND recent APK update, while removing clipboard-items.
        ClipboardFiles.clearTemporaryFiles(context, skipActiveTransfers = true, skipPendingUpdates = true)
        assertFalse(clipCache.exists())
        assertTrue(apkUpdate.exists())
        assertTrue(result.stageDir.exists())

        // Once transfer completes, its stage dir is cleaned up cleanly.
        SendStageManager.cleanupCompletedTransfers(
            context,
            listOf(
                FileTransfer(
                    transferId = "tx-1",
                    direction = "outgoing",
                    peerDeviceId = "p1",
                    peerDeviceName = "Mac",
                    totalFiles = 2,
                    completedFiles = 2,
                    totalBytes = 9,
                    transferredBytes = 9,
                    bytesPerSec = 0,
                    status = "completed",
                    currentFile = null,
                    note = null,
                    error = null,
                    savedPaths = emptyList()
                )
            )
        )
        assertFalse(result.stageDir.exists())
        assertFalse(SendStageManager.hasActiveStaging())
    }

    @Test
    fun bridgeParsesRichMetadataAndUsesBuildConfigVersionFallback() {
        val item = UniSyncBridge.parsePasteItem(
            JSONObject(
                """{
                    "id": "item-1",
                    "origin_device_id": "dev-1",
                    "origin_device_name": "PraBookPro",
                    "updated_ms": 12345,
                    "primary_type": "Image",
                    "preview_text": "",
                    "is_code_snippet": false,
                    "code_language": "kotlin",
                    "is_pinned": true,
                    "tags": ["design"],
                    "total_size_bytes": 4096,
                    "file_name": "shot.png",
                    "blob_cached": true,
                    "kept_offline": true,
                    "thumbnail_b64": "iVBORw0KGgo=",
                    "ocr_text": "Encrypted Precision",
                    "url_title": "UniSync Docs"
                }"""
            )
        )
        assertEquals("iVBORw0KGgo=", item.thumbnailB64)
        assertEquals("Encrypted Precision", item.ocrText)
        assertEquals("kotlin", item.codeLanguage)
        assertEquals("UniSync Docs", item.urlTitle)
        assertTrue(item.keptOffline)

        val status = UniSyncBridge.parseEngineStatus(
            JSONObject(
                """{
                    "device_id": "self-1",
                    "device_name": "Pixel 9",
                    "circle_id": "circle-1",
                    "circle_epoch": 3,
                    "quic_addr": "127.0.0.1:14129",
                    "peers": [],
                    "relay_configured": true
                }"""
            )
        )
        assertEquals(BuildConfig.VERSION_NAME, status.appVersion)
        assertNotEquals("0.2.0", status.appVersion)
        assertTrue(status.relayConfigured)
    }

    @Test
    fun colorParserProvidesHexRgbHslAndAlpha() {
        val indigo = requireNotNull(parseColorClip("#4F46E5"))
        assertEquals("#4F46E5", indigo.hex)
        assertEquals("rgb(79 70 229)", indigo.rgb)
        assertEquals("hsl(243 75% 59%)", indigo.hsl)
        assertEquals("100% (1.00)", indigo.alpha)

        val translucent = requireNotNull(parseColorClip("rgba(79, 70, 229, 0.5)"))
        assertEquals("#4F46E580", translucent.hex)
        assertTrue(translucent.hsl.contains("/ 0.50"))
        assertEquals("50% (0.50)", translucent.alpha)
    }

    @Test
    fun notificationStopAllowsExplicitRestartBeforeDestroy() {
        assertTrue(UniSyncForegroundService.profileDirectory(context).mkdirs())
        val service = Robolectric.buildService(UniSyncForegroundService::class.java).get()
        val state = ReflectionHelpers.getStaticField<kotlinx.coroutines.flow.MutableStateFlow<UniSyncForegroundService.EngineState>>(
            UniSyncForegroundService::class.java, "mutableEngineState"
        )
        state.value = UniSyncForegroundService.EngineState.READY
        service.onStartCommand(Intent(UniSyncForegroundService.ACTION_STOP), 0, 1)
        assertEquals(UniSyncForegroundService.EngineState.STOPPED, state.value)
        assertFalse(UniSyncForegroundService.resumeIfAllowed(context))
        assertTrue(UniSyncForegroundService.start(context))
        assertNotNull(shadowOf(RuntimeEnvironment.getApplication()).nextStartedService)
        service.onDestroy()
        assertTrue(UniSyncForegroundService.resumeIfAllowed(context))
        assertNull(shadowOf(RuntimeEnvironment.getApplication()).nextStartedService)
    }

    @Test
    fun droppedAndCancelledServiceRequestsCanBeRetried() {
        val app = shadowOf(RuntimeEnvironment.getApplication())
        assertTrue(UniSyncForegroundService.profileDirectory(context).mkdirs())
        assertTrue(UniSyncForegroundService.start(context))
        assertNotNull(app.nextStartedService)
        assertEquals(UniSyncForegroundService.EngineState.STOPPED, UniSyncForegroundService.engineState.value)
        android.os.SystemClock.sleep(10_001)
        assertTrue(UniSyncForegroundService.resumeIfAllowed(context))
        assertNotNull(app.nextStartedService)
        UniSyncForegroundService.stop(context)
        assertFalse(UniSyncForegroundService.resumeIfAllowed(context))
        assertTrue(UniSyncForegroundService.start(context))
        assertNotNull(app.nextStartedService)
    }

    @Test
    fun bootReceiverHandlesBootCompletedAndPackageReplaced() {
        val receiver = BootReceiver()
        // Without profile, no service is started.
        receiver.onReceive(context, Intent(Intent.ACTION_MY_PACKAGE_REPLACED))
        val app = shadowOf(RuntimeEnvironment.getApplication())
        assertFalse(UniSyncForegroundService.resumeIfAllowed(context))
        assertNull(app.nextStartedService)

        // Stop outlives a restart of the phone or an app update.
        assertTrue(UniSyncForegroundService.profileDirectory(context).mkdirs())
        UniSyncForegroundService.stop(context)
        UniSyncForegroundService.resetLifecycleForTesting()
        assertFalse(UniSyncForegroundService.resumeIfAllowed(context))
        receiver.onReceive(context, Intent(Intent.ACTION_BOOT_COMPLETED))
        receiver.onReceive(context, Intent(Intent.ACTION_MY_PACKAGE_REPLACED))
        assertNull(app.nextStartedService)

        // With profile present and sync on, MY_PACKAGE_REPLACED starts UniSyncForegroundService.
        UniSyncPrefs.setBoolean(context, UniSyncPrefs.KEY_STOPPED_BY_USER, false)
        receiver.onReceive(context, Intent(Intent.ACTION_MY_PACKAGE_REPLACED))
        val started = app.nextStartedService
        assertNotNull(started)
        assertEquals(UniSyncForegroundService::class.java.name, started.component?.className)
        // A resume while the start request is pending must not launch a duplicate service.
        assertTrue(UniSyncForegroundService.resumeIfAllowed(context))
        assertNull(app.nextStartedService)
    }

    @Test
    fun deviceNamePrefsPersistAndStatusReflectsRenamedPeers() {
        UniSyncPrefs.setDeviceName(context, "  Prabesh24Ultra  ")
        assertEquals("Prabesh24Ultra", UniSyncPrefs.deviceName(context))

        val status = UniSyncBridge.parseEngineStatus(
            JSONObject(
                """{
                    "device_id": "android-1",
                    "device_name": "Prabesh24Ultra",
                    "circle_id": "circle-1",
                    "circle_epoch": 4,
                    "quic_addr": "127.0.0.1:14129",
                    "peers": [
                        {
                            "device_id": "android-1",
                            "device_name": "Prabesh24Ultra",
                            "platform": "Android",
                            "is_self": true,
                            "connected": true
                        },
                        {
                            "device_id": "mac-1",
                            "device_name": "PraBookPro",
                            "platform": "macOS",
                            "is_self": false,
                            "connected": true,
                            "transport_tier": "Lan"
                        }
                    ]
                }"""
            )
        )
        assertEquals("Prabesh24Ultra", status.deviceName)
        assertEquals(2, status.peers.size)
        assertEquals("PraBookPro", status.peers.first { !it.isSelf }.deviceName)
    }

    @Test
    fun transfersTabUsesBidirectionalLabelAndIcon() {
        assertEquals("Transfers", AppTab.SEND.label)
        assertEquals(UniSyncIcons.Transfers, AppTab.SEND.selectedIcon)
        assertEquals(UniSyncIcons.TransfersOutlined, AppTab.SEND.unselectedIcon)
    }

    @Test
    fun parseVerifiedUpdatePathReadsSavedPathFromNativeBridgeResponse() {
        val okSavedPath = JSONObject(
            """{
                "ok": true,
                "data": {
                    "version": "0.5.2",
                    "saved_path": "/data/user/0/org.unisync.android/cache/updates/UniSync-0.5.2-android.apk",
                    "size_bytes": 72447260,
                    "verified_ed25519": true,
                    "sha256_hex": "deadbeef"
                }
            }"""
        )
        assertEquals(
            "/data/user/0/org.unisync.android/cache/updates/UniSync-0.5.2-android.apk",
            UniSyncBridge.parseVerifiedUpdatePath(okSavedPath)
        )

        val failed = JSONObject("""{"ok": false, "error": "signature mismatch"}""")
        assertNull(UniSyncBridge.parseVerifiedUpdatePath(failed))
        assertNull(UniSyncBridge.parseVerifiedUpdatePath(JSONObject("""{"ok": true, "data": {}}""")))
        assertNull(UniSyncBridge.parseVerifiedUpdatePath(null))
    }

    private fun setClipTimestamp(ts: Long) {
        ReflectionHelpers.callInstanceMethod<Void>(
            clipboard.primaryClipDescription,
            "setTimestamp",
            ReflectionHelpers.ClassParameter.from(Long::class.javaPrimitiveType, ts)
        )
    }

    private fun textItem(id: String, text: String, createdMs: Long) = PasteItem(
        id = id,
        originDeviceId = "peer-1",
        originDeviceName = "PraBookPro",
        updatedMs = createdMs,
        primaryType = "Text",
        previewText = text,
        sourceAppName = null,
        isCodeSnippet = false,
        codeLanguage = null,
        isPinned = false,
        tags = emptyList(),
        totalSizeBytes = text.length.toLong(),
        fileName = null,
        blobCached = true,
        createdMs = createdMs
    )
}
