package org.unisync.android.nativebridge

import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.channels.BufferOverflow
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableSharedFlow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.SharedFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import org.json.JSONArray
import org.json.JSONObject
import org.unisync.android.BuildConfig
import org.unisync.android.clipboard.SendStageManager
import org.unisync.android.clipboard.mimeForName
import org.unisync.android.security.AndroidKeystoreVault
import java.util.concurrent.atomic.AtomicLong
import java.util.function.LongSupplier
import kotlin.collections.IndexedValue

data class PasteItem(
    val id: String,
    val originDeviceId: String,
    val originDeviceName: String,
    val updatedMs: Long,
    val primaryType: String,
    val previewText: String,
    val sourceAppName: String?,
    val isCodeSnippet: Boolean,
    val codeLanguage: String?,
    val isPinned: Boolean,
    val tags: List<String>,
    val totalSizeBytes: Long,
    val fileName: String?,
    val blobCached: Boolean,
    val mimeType: String? = null,
    val clipboardHtml: String? = null,
    val createdMs: Long = updatedMs,
    val keptOffline: Boolean = false,
    val thumbnailB64: String? = null,
    val ocrText: String? = null,
    val urlTitle: String? = null,
    val updatedDeviceId: String? = null,
    val expiresAtMs: Long? = null,
    val otpInfo: OtpInfo? = null,
    val smartLens: SmartLens? = null,
    val detectedEntities: List<DetectedEntity> = emptyList(),
    val ackedPeerIds: List<String> = emptyList(),
    val gatedPeerIds: List<String> = emptyList(),
    val imageFiles: List<IndexedValue<String>> = emptyList(),
    val updatedLogical: Long = 0,
    val textSpilled: Boolean? = null,
    val manifestSpilled: Boolean = false,
    // updatedMs tracks all changes, including pin, tag, deletion and restore.
    val copiedMs: Long = createdMs,
    val copiedLogical: Long = 0
) {
    val isAttachment: Boolean get() = primaryType == "File" || primaryType == "Image"
    val isOtp: Boolean get() = otpInfo != null

    /** When the code stops being offered. Only a received code is also deleted then. */
    val codeExpiresAtMs: Long? get() = expiresAtMs ?: otpInfo?.badgeExpiresAtMs

    fun codeExpired(nowMs: Long = System.currentTimeMillis()): Boolean =
        codeExpiresAtMs?.let { it <= nowMs } == true

    /** Burning deletes a received code. Text the user copied is kept, so it can't be burned. */
    val codeCanBeBurned: Boolean get() = isOtp && expiresAtMs != null

    fun isExpired(nowMs: Long = System.currentTimeMillis()): Boolean =
        expiresAtMs != null && expiresAtMs <= nowMs
}

data class PeerInfo(
    val deviceId: String,
    val deviceName: String,
    val platform: String,
    val isSelf: Boolean,
    val connected: Boolean,
    val transportTier: String?,
    val seenOnLan: Boolean = false,
    val lastSeenMs: Long? = null,
    val lastConnectedMs: Long? = null,
    val lastError: String? = null,
    val nextRetryMs: Long? = null,
    val directLookupReady: Boolean = false,
    val directCloseReason: String? = null,
    val irohLookupReady: Boolean = false,
    val irohCloseReason: String? = null
)

data class NearbyDevice(val deviceId: String, val name: String, val platform: String)

data class NearbyPairingPrompt(
    val requestId: String,
    val deviceName: String,
    val platform: String,
    /** Six digits to compare on both screens. Empty when a PIN or QR code was used. */
    val code: String,
    val incoming: Boolean,
    /** This phone approved and the other device has not answered yet. */
    val approved: Boolean = false
)

data class EngineStatus(
    val deviceId: String,
    val deviceName: String,
    val appVersion: String,
    val circleId: String,
    val circleEpoch: Long,
    val quicAddr: String,
    val irohNodeId: String?,
    val peers: List<PeerInfo>,
    val nearby: List<NearbyDevice> = emptyList(),
    val nearbyPairing: NearbyPairingPrompt? = null,
    val relayConfigured: Boolean = false
)

data class FileTransfer(
    val transferId: String,
    val direction: String,
    val peerDeviceId: String,
    val peerDeviceName: String,
    val totalFiles: Int,
    val completedFiles: Int,
    val totalBytes: Long,
    val transferredBytes: Long,
    val bytesPerSec: Long,
    val status: String,
    val currentFile: String?,
    val note: String?,
    val error: String?,
    val savedPaths: List<String>,
    val needsSources: Boolean = false
)

data class UpdateCheckInfo(
    val currentVersion: String,
    val latestVersion: String,
    val updateAvailable: Boolean,
    val signatureVerificationReady: Boolean,
    val releaseNotes: String?,
    val downloadUrl: String?
)

data class ItemText(
    val text: String?,
    val html: String?,
    val rtfB64: String?
)

interface NativeCallback {
    fun onRemotePasteReceived(itemJson: String)
    fun onStateChanged()
}

/**
 * Singleton JNI bridge wrapping the Rust `unisync-ffi` (`libunisync_ffi.so`) engine.
 */
object UniSyncBridge {
    private const val STATUS_DEBOUNCE_MS = 160L
    private const val STATUS_COALESCE_MS = 250L
    internal const val REMOTE_PASTE_BUFFER_CAPACITY = 256

    private val READ_ONLY_TEAMS_OPS = setOf("teams.state", "teams.list", "teams.invite")
    private val READ_ONLY_TEAM_OPS = setOf("team.state", "team.list", "team.invite")
    private val READ_ONLY_INBOX_OPS = setOf("inbox.list", "inbox.history", "inbox.inspectOffer", "inbox.copy")
    private val READ_ONLY_DISPATCH_OPS = setOf(
        "dispatch.clips",
        "dispatch.screen",
        "dispatch.receipts",
        "dispatch.history",
        "dispatch.multiTeamResult"
    )
    private val READ_ONLY_SPACES_OPS = setOf("spaces.state", "spaces.item")
    private val MUTATING_SHARE_OPS = setOf("share.setMetadata", "share.tag")
    private val MUTATING_CONTROLS_OPS = setOf(
        "controls.run_gc",
        "controls.clear_finished_transfers",
        "controls.clear_unpinned_local",
        "controls.set_policy",
        "controls.reset_pairing_lockout"
    )
    private val MUTATING_REMOTE_OPS = setOf("remote.setGrant", "remote.revokeGrant", "remote.requestChange")
    private val MUTATING_MAIL_OPS = setOf("mail.start", "mail.stop")
    private val MUTATING_SHELF_OPS = setOf(
        "shelf.spaces.set",
        "shelf.clip.pin",
        "shelf.clip.action",
        "shelf.prefs.set_device",
        "shelf.prefs.save",
        "shelf.prefs.reset"
    )
    private val MUTATING_STACK_OPS = setOf(
        "stack.load",
        "stack.enqueue",
        "stack.remove",
        "stack.reorder",
        "stack.reverse",
        "stack.set_mode",
        "stack.paste_next",
        "stack.ack",
        "stack.join",
        "stack.undo",
        "stack.redo",
        "stack.clear",
        "stack.lock"
    )
    private val MUTATING_MISC_OPS = setOf("backup.restore", "workspace.sync", "workspace.linkPreviews")

    @Volatile
    private var libraryLoaded = false

    @Volatile
    internal var workspaceInvokerForTesting: ((String, String) -> String)? = null

    @Volatile
    internal var transferListForTesting: String? = null

    private val bridgeScope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
    private val statusRefreshLock = Any()
    private var pendingStatusRefresh: Job? = null
    private val lastStatusFetchMs = AtomicLong(0L)

    private val _stateVersion = MutableStateFlow(0L)
    val stateVersion: StateFlow<Long> = _stateVersion

    private val _status = MutableStateFlow<EngineStatus?>(null)
    val status: StateFlow<EngineStatus?> = _status.asStateFlow()

    private val _relayConfigured = MutableStateFlow(false)
    val relayConfigured: StateFlow<Boolean> = _relayConfigured.asStateFlow()

    private val _remotePastes = MutableSharedFlow<PasteItem>(
        extraBufferCapacity = REMOTE_PASTE_BUFFER_CAPACITY,
        onBufferOverflow = BufferOverflow.DROP_OLDEST
    )
    val remotePastes: SharedFlow<PasteItem> = _remotePastes

    internal fun resetTestingHooks() {
        workspaceInvokerForTesting = null
        transferListForTesting = null
    }

    internal fun dispatchRemotePasteJson(itemJson: String): Boolean = runCatching {
        val item = parsePasteItem(JSONObject(itemJson))
        dispatchRemotePaste(item)
    }.getOrDefault(false)

    internal fun dispatchRemotePaste(item: PasteItem): Boolean {
        val emitted = _remotePastes.tryEmit(item)
        if (item.isOtp) {
            // Advance stateVersion so OTP reconciliation from listActiveOtps() runs even under heavy bursts.
            bumpStateVersion()
        }
        return emitted
    }

    internal fun shouldBumpStateVersion(operation: String): Boolean {
        val op = operation.trim()
        return when {
            op.startsWith("teams.") -> op !in READ_ONLY_TEAMS_OPS
            op.startsWith("team.") -> op !in READ_ONLY_TEAM_OPS
            op.startsWith("inbox.") -> op !in READ_ONLY_INBOX_OPS
            op.startsWith("dispatch.") -> op !in READ_ONLY_DISPATCH_OPS
            op.startsWith("spaces.") -> op !in READ_ONLY_SPACES_OPS
            op.startsWith("share.") -> op in MUTATING_SHARE_OPS
            op.startsWith("controls.") -> op in MUTATING_CONTROLS_OPS
            op.startsWith("remote.") -> op in MUTATING_REMOTE_OPS
            op.startsWith("mail.") -> op in MUTATING_MAIL_OPS
            op.startsWith("shelf.") -> op in MUTATING_SHELF_OPS
            op.startsWith("stack.") -> op in MUTATING_STACK_OPS
            else -> op in MUTATING_MISC_OPS
        }
    }

    private fun ensureLoaded() {
        if (!libraryLoaded) {
            synchronized(this) {
                if (!libraryLoaded) {
                    System.loadLibrary("unisync_ffi")
                    libraryLoaded = true
                }
            }
        }
    }

    private fun bumpStateVersion() {
        _stateVersion.update { it + 1 }
        scheduleStatusRefresh(debounceMs = STATUS_DEBOUNCE_MS)
    }

    private fun scheduleStatusRefresh(debounceMs: Long) {
        if (!libraryLoaded) return
        synchronized(statusRefreshLock) {
            pendingStatusRefresh?.cancel()
            pendingStatusRefresh = bridgeScope.launch {
                if (debounceMs > 0L) delay(debounceMs)
                runCatching { fetchStatusNow() }
            }
        }
    }

    /**
     * Triggers a single debounced status refresh across all observers (`UniSyncApp`,
     * `UniSyncForegroundService`, `UniSyncImeService`), coalescing rapid calls to avoid
     * redundant JNI `nativeGetStatus()` storms.
     */
    fun refreshStatus(force: Boolean = false) {
        if (!libraryLoaded) return
        val now = System.currentTimeMillis()
        if (!force && now - lastStatusFetchMs.get() < STATUS_COALESCE_MS) return
        scheduleStatusRefresh(debounceMs = if (force) 0L else 60L)
    }

    private external fun nativeRegisterKeystoreVault(dataDir: String, vault: Any?): String
    private external fun nativeStart(
        dataDir: String,
        deviceName: String,
        port: Int,
        callback: NativeCallback
    ): String

    private external fun nativeStop(): String
    private external fun nativeRestoreMigration(fd: Int, dataDir: String, passphrase: String): String

    fun restoreMigration(archive: android.os.ParcelFileDescriptor, dataDir: String, passphrase: String): JSONObject {
        ensureLoaded()
        // The native restore owns and closes the detached descriptor.
        return JSONObject(nativeRestoreMigration(archive.detachFd(), dataDir, passphrase))
    }

    private external fun nativeGetStatus(): String
    private external fun nativeRefreshConnectivity(): String
    private external fun nativeSearchItems(query: String, pinnedOnly: Boolean, limit: Int): String
    private external fun nativeWorkspace(operation: String, args: String): String
    private external fun nativeCaptureText(
        text: String,
        html: String,
        sourceApp: String,
        isSensitive: Boolean,
        teamOnly: Boolean
    ): String

    private external fun nativeCaptureImage(bytes: ByteArray, mimeType: String, sourceApp: String): String
    private external fun nativeCaptureScreenshot(
        bytes: ByteArray, mimeType: String, share: Boolean, previous: String?, historyAtMs: LongSupplier
    ): String
    private external fun nativeCaptureScreenshotFile(
        path: String, mimeType: String, share: Boolean, thumbnail: ByteArray?, previous: String?, historyAtMs: LongSupplier
    ): String
    private external fun nativeCaptureImageFile(path: String, mimeType: String, sourceApp: String, teamOnly: Boolean): String
    private external fun nativeCaptureFiles(pathsJson: String, sourceApp: String, teamOnly: Boolean): String
    private external fun nativeCleanupClipboardImports(): String
    private external fun nativePullBlob(itemId: String, outPath: String): String
    private external fun nativeReadCachedImageComponent(itemId: String, fileEntryIndex: Int, maxBytes: Long): ByteArray?
    private external fun nativeItemText(itemId: String): String
    private external fun nativeGetClipboardDownloadPolicy(): String
    private external fun nativeSetClipboardDownloadPolicy(mode: String, limitBytes: Long, applyToCircle: Boolean): String
    private external fun nativeKeepClipboardItemOffline(id: String): String
    private external fun nativeClipboardDeliveryStatus(itemId: String): String
    private external fun nativeSendFiles(peerId: String, pathsJson: String, note: String): String
    private external fun nativeListTransfers(): String
    private external fun nativeAcceptTransfer(transferId: String, saveDir: String): String
    private external fun nativeDeclineTransfer(transferId: String, reason: String): String
    private external fun nativeCancelTransfer(transferId: String, reason: String): String
    private external fun nativeConfigureTransfers(autoAccept: Boolean, downloadDir: String): String
    private external fun nativeCheckForUpdates(feedUrl: String): String
    private external fun nativeDownloadVerifiedUpdate(feedUrl: String, destDir: String): String
    private external fun nativeStartPairing(qrMode: Boolean): String
    private external fun nativeCancelPinPairing()
    private external fun nativePairWithPin(addr: String, pin: String): String
    private external fun nativePairingJoinDetails(uri: String): String
    private external fun nativeJoinWithPin(target: String, pin: String, replaceCircle: Boolean, circle: String): String
    private external fun nativeJoinWithQr(uri: String, replaceCircle: Boolean, circle: String): String
    private external fun nativePairWithPinAuto(target: String, pin: String): String
    private external fun nativePairWithQr(uri: String): String
    private external fun nativeRequestNearbyPairing(deviceId: String): String
    private external fun nativeRespondToNearbyPairing(requestId: String, approve: Boolean): String
    private external fun nativeDeleteItem(itemId: String, localOnly: Boolean): String
    private external fun nativeRestoreItem(itemId: String): String
    private external fun nativePromoteItem(itemId: String): String
    private external fun nativeEditText(itemId: String, newText: String, newHtml: String): String
    private external fun nativeSetTags(itemId: String, tagsJson: String): String
    private external fun nativeSetOcrText(itemId: String, ocrText: String): String
    private external fun nativeSetDeviceName(deviceName: String): String
    private external fun nativeSetPinned(itemId: String, pinned: Boolean): String
    private external fun nativeRevokeDevice(deviceId: String, reason: String): String
    private external fun nativeConfigureRelay(url: String, token: String): String
    private external fun nativeCaptureOtp(inputJson: String): String
    private external fun nativeConsumeOtp(itemId: String, burn: Boolean): String
    private external fun nativeDismissOtp(itemId: String, suppressSender: Boolean): String
    private external fun nativeListActiveOtps(): String
    private external fun nativeGetOtpConfig(): String
    private external fun nativeSetOtpConfig(configJson: String): String
    private external fun nativeSmartLensCounts(): String

    fun registerKeystoreVault(dataDir: String): JSONObject {
        ensureLoaded()
        return try {
            JSONObject(nativeRegisterKeystoreVault(dataDir, AndroidKeystoreVault))
        } catch (e: UnsatisfiedLinkError) {
            JSONObject().put("ok", false).put("error", e.message ?: "Keystore vault unavailable")
        }
    }

    fun start(dataDir: String, deviceName: String, port: Int = 14129): JSONObject {
        ensureLoaded()
        val vault = runCatching { registerKeystoreVault(dataDir) }
            .getOrElse { JSONObject().put("error", it.message ?: "Keystore vault unavailable") }
        secureStorageFailure(vault)?.let { return it }
        val cb = object : NativeCallback {
            override fun onRemotePasteReceived(itemJson: String) {
                dispatchRemotePasteJson(itemJson)
            }

            override fun onStateChanged() {
                bumpStateVersion()
            }
        }
        val result = JSONObject(nativeStart(dataDir, deviceName, port, cb))
        if (result.optBoolean("ok")) {
            bumpStateVersion()
            scheduleStatusRefresh(debounceMs = 0L)
        }
        return result
    }

    /** Without the Keystore the engine would keep its identity key unencrypted, so don't start it. */
    internal fun secureStorageFailure(registration: JSONObject): JSONObject? =
        if (registration.optBoolean("ok")) null
        else JSONObject()
            .put("ok", false)
            .put("error", registration.optString("error", "Keystore vault unavailable"))
            .put("user_message", "Secure storage isn't available on this phone")

    fun stop() {
        synchronized(statusRefreshLock) {
            pendingStatusRefresh?.cancel()
            pendingStatusRefresh = null
        }
        _status.value = null
        _relayConfigured.value = false
        if (!libraryLoaded) return
        nativeStop()
    }

    fun refreshConnectivity() {
        if (!libraryLoaded) return
        nativeRefreshConnectivity()
        refreshStatus(force = true)
    }

    fun getStatus(): EngineStatus? {
        if (!libraryLoaded) return null
        return fetchStatusNow()
    }

    private fun fetchStatusNow(): EngineStatus? {
        if (!libraryLoaded) return null
        lastStatusFetchMs.set(System.currentTimeMillis())
        val resp = JSONObject(nativeGetStatus())
        if (!resp.optBoolean("ok", false)) return null
        val d = resp.optJSONObject("data") ?: return null
        val parsed = parseEngineStatus(d, fallbackRelayActive = _relayConfigured.value)
        _status.value = parsed
        return parsed
    }

    internal fun parseEngineStatus(d: JSONObject, fallbackRelayActive: Boolean = false): EngineStatus {
        val peersArr = d.optJSONArray("peers") ?: JSONArray()
        val peers = (0 until peersArr.length()).map { i ->
            val p = peersArr.getJSONObject(i)
            PeerInfo(
                deviceId = p.optString("device_id"),
                deviceName = p.optString("device_name"),
                platform = p.optString("platform"),
                isSelf = p.optBoolean("is_self"),
                connected = p.optBoolean("connected"),
                transportTier = p.optString("transport_tier").takeIf { it.isNotEmpty() && it != "null" },
                seenOnLan = p.optBoolean("seen_on_lan"),
                lastSeenMs = p.takeLong("last_seen_ms"),
                lastConnectedMs = p.takeLong("last_connected_ms"),
                lastError = p.optString("last_error").takeIf { it.isNotEmpty() && it != "null" },
                nextRetryMs = p.takeLong("next_retry_ms"),
                directLookupReady = p.optBoolean("direct_lookup_ready"),
                directCloseReason = p.optString("direct_close_reason").takeIf { it.isNotEmpty() && it != "null" },
                irohLookupReady = p.optBoolean("iroh_lookup_ready"),
                irohCloseReason = p.optString("iroh_close_reason").takeIf { it.isNotEmpty() && it != "null" }
            )
        }
        val nearby = d.optJSONArray("nearby_unpaired") ?: JSONArray()
        val prompt = d.optJSONObject("nearby_pairing")
        val relayFromEngine = when {
            d.has("relay_configured") && !d.isNull("relay_configured") -> d.optBoolean("relay_configured", false)
            d.has("relay_url") && !d.isNull("relay_url") -> d.optString("relay_url").isNotBlank()
            else -> fallbackRelayActive
        }
        return EngineStatus(
            deviceId = d.optString("device_id"),
            deviceName = d.optString("device_name"),
            appVersion = d.optString("app_version").takeIf { it.isNotBlank() && it != "null" } ?: BuildConfig.VERSION_NAME,
            circleId = d.optString("circle_id"),
            circleEpoch = d.optLong("circle_epoch"),
            quicAddr = d.optString("quic_addr"),
            irohNodeId = d.optString("iroh_node_id").takeIf { it.isNotEmpty() && it != "null" },
            peers = peers,
            nearby = (0 until nearby.length()).mapNotNull { index ->
                val peer = nearby.getJSONObject(index)
                if (peer.optBoolean("supports_nearby_pairing")) {
                    NearbyDevice(peer.getString("device_id"), peer.getString("device_name"), peer.getString("platform"))
                } else null
            },
            nearbyPairing = prompt?.let {
                NearbyPairingPrompt(
                    it.getString("request_id"),
                    it.getString("device_name"),
                    it.getString("platform"),
                    it.getString("verification_code"),
                    it.getBoolean("incoming"),
                    it.optBoolean("approved")
                )
            },
            relayConfigured = relayFromEngine
        )
    }

    fun requestNearbyPairing(deviceId: String): JSONObject {
        ensureLoaded()
        val res = JSONObject(nativeRequestNearbyPairing(deviceId))
        bumpStateVersion()
        return res
    }

    fun respondToNearbyPairing(requestId: String, approve: Boolean): JSONObject {
        ensureLoaded()
        val res = JSONObject(nativeRespondToNearbyPairing(requestId, approve))
        bumpStateVersion()
        return res
    }

    /** Blocking, like the other engine calls. Arguments may contain credentials. */
    fun workspace(operation: String, args: JSONObject = JSONObject()): JSONObject {
        val raw = workspaceInvokerForTesting?.invoke(operation, args.toString()) ?: run {
            ensureLoaded()
            nativeWorkspace(operation, args.toString())
        }
        val data = resultData(raw)
        if (operation.trim() == "controls.clear_finished_transfers") {
            data.optJSONArray("cleared_ids")?.let { cleared ->
                SendStageManager.releaseCleared((0 until cleared.length()).mapTo(mutableSetOf()) { cleared.getString(it) })
            }
        }
        if (shouldBumpStateVersion(operation)) bumpStateVersion()
        return data
    }

    internal fun visibleInWorkspace(id: String): Boolean = runCatching {
        workspace("workspace.visible", JSONObject().put("item_id", id)).getBoolean("visible")
    }.getOrDefault(false)

    fun searchItems(query: String = "", pinnedOnly: Boolean = false, limit: Int = 60): List<PasteItem> {
        if (!libraryLoaded) return emptyList()
        val resp = JSONObject(nativeSearchItems(query, pinnedOnly, limit))
        if (!resp.optBoolean("ok", false)) return emptyList()
        val arr = resp.optJSONArray("data") ?: return emptyList()
        return (0 until arr.length()).map { parsePasteItem(arr.getJSONObject(it)) }
    }

    fun captureText(
        text: String,
        html: String? = null,
        sourceApp: String = "Android",
        isSensitive: Boolean = false,
        teamOnly: Boolean = false
    ): JSONObject {
        ensureLoaded()
        val res = JSONObject(nativeCaptureText(text, html ?: "", sourceApp, isSensitive, teamOnly))
        bumpStateVersion()
        return res
    }

    fun captureImage(bytes: ByteArray, mimeType: String, sourceApp: String = "Android"): JSONObject {
        ensureLoaded()
        val res = JSONObject(nativeCaptureImage(bytes, mimeType, sourceApp))
        bumpStateVersion()
        return res
    }

    fun captureImageFile(path: String, mimeType: String, sourceApp: String = "Android", teamOnly: Boolean = false): JSONObject {
        ensureLoaded()
        val res = JSONObject(nativeCaptureImageFile(path, mimeType, sourceApp, teamOnly))
        bumpStateVersion()
        return res
    }

    internal fun captureScreenshot(
        bytes: ByteArray, mime: String, share: Boolean, previous: String?, historyAtMs: LongSupplier
    ): JSONObject {
        ensureLoaded()
        val result = JSONObject(nativeCaptureScreenshot(bytes, mime, share, previous, historyAtMs))
        if (result.optBoolean("ok")) bumpStateVersion()
        return result
    }

    internal fun captureScreenshotFile(
        path: String, mime: String, share: Boolean, thumbnail: ByteArray?, previous: String?, historyAtMs: LongSupplier
    ): JSONObject {
        ensureLoaded()
        val result = JSONObject(nativeCaptureScreenshotFile(path, mime, share, thumbnail, previous, historyAtMs))
        if (result.optBoolean("ok")) bumpStateVersion()
        return result
    }

    fun captureFiles(paths: List<String>, sourceApp: String = "Android", teamOnly: Boolean = false): JSONObject {
        ensureLoaded()
        val res = JSONObject(nativeCaptureFiles(JSONArray(paths).toString(), sourceApp, teamOnly))
        bumpStateVersion()
        return res
    }

    fun cleanupClipboardImports() {
        if (libraryLoaded) nativeCleanupClipboardImports()
    }

    fun pullBlob(itemId: String, outPath: String): JSONObject {
        ensureLoaded()
        val res = JSONObject(nativePullBlob(itemId, outPath))
        if (res.optBoolean("ok")) bumpStateVersion()
        return res
    }

    /** Blocking local read for image previews. A missing component never starts a transfer. */
    fun readCachedImageComponent(itemId: String, fileEntryIndex: Int?, maxBytes: Long): ByteArray? =
        if (libraryLoaded) nativeReadCachedImageComponent(itemId, fileEntryIndex ?: -1, maxBytes) else null

    /** Hydrates full plain text, HTML, and base64 RTF (including >64 KiB spilled text blobs). */
    fun itemText(itemId: String): ItemText? {
        if (!libraryLoaded) return null
        val resp = JSONObject(nativeItemText(itemId))
        if (!resp.optBoolean("ok", false)) return null
        val d = resp.optJSONObject("data") ?: return null
        return ItemText(
            text = d.optNonBlankString("text"),
            html = d.optNonBlankString("html"),
            rtfB64 = d.optNonBlankString("rtf_b64")
        )
    }

    fun clipboardDeliveryStatus(itemId: String): List<String> {
        if (!libraryLoaded) return emptyList()
        val resp = JSONObject(nativeClipboardDeliveryStatus(itemId))
        if (!resp.optBoolean("ok", false)) return emptyList()
        val arr = resp.optJSONObject("data")?.optJSONArray("acknowledged_device_ids") ?: return emptyList()
        return (0 until arr.length()).map { arr.getString(it) }
    }

    internal fun clipboardDownloadPolicy(): ClipboardDownloadPolicyState {
        ensureLoaded()
        return parseClipboardDownloadPolicyState(resultData(nativeGetClipboardDownloadPolicy()))
    }

    internal fun setClipboardDownloadPolicy(
        policy: ClipboardDownloadPolicy,
        applyToCircle: Boolean
    ): ClipboardDownloadPolicyState {
        ensureLoaded()
        val data = resultData(nativeSetClipboardDownloadPolicy(policy.mode.wireValue, policy.limitBytes, applyToCircle))
        bumpStateVersion()
        return parseClipboardDownloadPolicyState(data)
    }

    internal fun keepClipboardItemOffline(id: String) {
        ensureLoaded()
        check(resultData(nativeKeepClipboardItemOffline(id)).getBoolean("kept_offline"))
        bumpStateVersion()
    }

    private fun resultData(raw: String): JSONObject {
        val response = JSONObject(raw)
        check(response.optBoolean("ok")) { response.optString("error", "UniSync is unavailable") }
        return response.getJSONObject("data")
    }

    // Direct Any-Size File Transfers
    fun sendFiles(peerId: String, paths: List<String>, note: String? = null): JSONObject =
        sendFiles(peerId, paths, note, emptyList())

    internal fun sendFiles(peerId: String, paths: List<String>, note: String?, itemIds: List<String>): JSONObject {
        ensureLoaded()
        val res = JSONObject(nativeSendFiles(peerId, transferSources(paths, itemIds), note ?: ""))
        bumpStateVersion()
        return res
    }

    internal fun transferSources(paths: List<String>, itemIds: List<String>): String {
        if (itemIds.isEmpty()) return JSONArray(paths).toString()
        return JSONObject().put("paths", JSONArray(paths)).put("item_ids", JSONArray(itemIds)).toString()
    }

    fun listTransfers(): List<FileTransfer> {
        val resp = JSONObject(transferListForTesting ?: run {
            // Cleanup must distinguish an unavailable engine from a successful empty snapshot.
            check(libraryLoaded) { "Transfer engine unavailable" }
            nativeListTransfers()
        })
        check(resp.optBoolean("ok")) { "Transfer list unavailable" }
        val arr = resp.getJSONArray("data")
        return (0 until arr.length()).map { i ->
            val o = arr.getJSONObject(i)
            val paths = o.optJSONArray("saved_paths") ?: JSONArray()
            FileTransfer(
                transferId = o.optString("transfer_id"),
                direction = o.optString("direction"),
                peerDeviceId = o.optString("peer_device_id"),
                peerDeviceName = o.optString("peer_device_name"),
                totalFiles = o.optInt("total_files"),
                completedFiles = o.optInt("completed_files"),
                totalBytes = o.optLong("total_bytes"),
                transferredBytes = o.optLong("transferred_bytes"),
                bytesPerSec = o.optLong("bytes_per_sec"),
                status = o.optString("status"),
                currentFile = o.optString("current_file").takeIf { it.isNotEmpty() && it != "null" },
                note = o.opt("note") as? String,
                error = o.optString("error").takeIf { it.isNotEmpty() && it != "null" },
                savedPaths = (0 until paths.length()).map { paths.getString(it) },
                needsSources = o.optBoolean("needs_sources", false)
            )
        }
    }

    fun acceptTransfer(transferId: String, saveDir: String? = null): JSONObject {
        ensureLoaded()
        val res = JSONObject(nativeAcceptTransfer(transferId, saveDir ?: ""))
        bumpStateVersion()
        return res
    }

    fun declineTransfer(transferId: String, reason: String = "Declined"): JSONObject {
        ensureLoaded()
        val res = JSONObject(nativeDeclineTransfer(transferId, reason))
        bumpStateVersion()
        return res
    }

    fun cancelTransfer(transferId: String, reason: String = "Cancelled"): JSONObject {
        ensureLoaded()
        val res = JSONObject(nativeCancelTransfer(transferId, reason))
        bumpStateVersion()
        return res
    }

    fun configureTransfers(autoAccept: Boolean, downloadDir: String?): JSONObject {
        ensureLoaded()
        return JSONObject(nativeConfigureTransfers(autoAccept, downloadDir ?: ""))
    }

    // Sparkle 2.0 Appcast Ed25519 Updates
    fun checkForUpdates(feedUrl: String? = null): Result<UpdateCheckInfo> {
        return try {
            ensureLoaded()
            val resp = JSONObject(nativeCheckForUpdates(feedUrl ?: ""))
            if (!resp.optBoolean("ok", false)) {
                return Result.failure(RuntimeException(resp.optString("error", "update check failed")))
            }
            val d = resp.getJSONObject("data")
            Result.success(
                UpdateCheckInfo(
                    currentVersion = d.optString("current_version", BuildConfig.VERSION_NAME),
                    latestVersion = d.optString("latest_version"),
                    updateAvailable = d.optBoolean("update_available"),
                    signatureVerificationReady = d.optBoolean("signature_verification_ready"),
                    releaseNotes = d.optString("release_notes").takeIf { it.isNotEmpty() && it != "null" },
                    downloadUrl = d.optString("download_url").takeIf { it.isNotEmpty() && it != "null" }
                )
            )
        } catch (e: UnsatisfiedLinkError) {
            Result.failure(RuntimeException("Update check is unavailable in this build", e))
        } catch (e: Exception) {
            Result.failure(e)
        }
    }

    fun downloadVerifiedUpdate(destDir: String, feedUrl: String? = null): JSONObject {
        return try {
            ensureLoaded()
            JSONObject(nativeDownloadVerifiedUpdate(feedUrl ?: "", destDir))
        } catch (_: UnsatisfiedLinkError) {
            JSONObject().put("ok", false).put("error", "Update download is unavailable in this build")
        }
    }

    /** Extracts the verified local package path from a [downloadVerifiedUpdate] JSON response. */
    fun parseVerifiedUpdatePath(response: JSONObject?): String? {
        if (response?.optBoolean("ok", false) != true) return null
        val data = response.optJSONObject("data") ?: return null
        return data.optString("saved_path")
            .takeIf { it.isNotBlank() && it != "null" }
            ?: data.optString("path").takeIf { it.isNotBlank() && it != "null" }
    }

    fun startPairing(qrMode: Boolean): JSONObject {
        ensureLoaded()
        return JSONObject(nativeStartPairing(qrMode))
    }

    fun cancelPinPairing() {
        try {
            ensureLoaded()
            nativeCancelPinPairing()
        } catch (_: UnsatisfiedLinkError) {
            // Gracefully ignore if an older native library build lacks the cancel symbol.
        }
    }

    fun pairWithPin(addr: String, pin: String): JSONObject {
        ensureLoaded()
        val res = JSONObject(nativePairWithPin(addr, pin))
        bumpStateVersion()
        return res
    }

    /** What joining would do, to show before the user decides. An empty [uri] stands for a PIN. */
    fun pairingJoinDetails(uri: String): JSONObject {
        ensureLoaded()
        return JSONObject(nativePairingJoinDetails(uri))
    }

    /** [circle] is the value from [pairingJoinDetails] that the user saw; joining fails if it changed. */
    fun joinWithPin(target: String, pin: String, replaceCircle: Boolean, circle: String): JSONObject {
        ensureLoaded()
        val res = JSONObject(nativeJoinWithPin(target, pin, replaceCircle, circle))
        bumpStateVersion()
        return res
    }

    /** See [joinWithPin]. */
    fun joinWithQr(uri: String, replaceCircle: Boolean, circle: String): JSONObject {
        ensureLoaded()
        val res = JSONObject(nativeJoinWithQr(uri, replaceCircle, circle))
        bumpStateVersion()
        return res
    }

    fun pairWithPinAuto(target: String, pin: String): JSONObject {
        ensureLoaded()
        val res = JSONObject(nativePairWithPinAuto(target, pin))
        bumpStateVersion()
        return res
    }

    fun pairWithQr(uri: String): JSONObject {
        ensureLoaded()
        val res = JSONObject(nativePairWithQr(uri))
        bumpStateVersion()
        return res
    }

    fun deleteItem(itemId: String, localOnly: Boolean = false): JSONObject {
        ensureLoaded()
        val res = JSONObject(nativeDeleteItem(itemId, localOnly))
        bumpStateVersion()
        return res
    }

    fun restoreItem(itemId: String): JSONObject {
        ensureLoaded()
        val res = JSONObject(nativeRestoreItem(itemId))
        bumpStateVersion()
        return res
    }

    fun promoteItem(itemId: String): PasteItem? {
        if (!libraryLoaded) return null
        return try {
            val resp = JSONObject(nativePromoteItem(itemId))
            if (!resp.optBoolean("ok", false)) return null
            val data = resp.optJSONObject("data") ?: return null
            val promoted = data.optJSONObject("item")?.let { parsePasteItem(it) }
            if (data.optBoolean("promoted", false)) {
                bumpStateVersion()
            }
            promoted
        } catch (_: UnsatisfiedLinkError) {
            null
        }
    }

    fun editText(itemId: String, newText: String, newHtml: String? = null): JSONObject {
        ensureLoaded()
        val res = JSONObject(nativeEditText(itemId, newText, newHtml ?: ""))
        bumpStateVersion()
        return res
    }

    fun setTags(itemId: String, tags: List<String>): JSONObject {
        ensureLoaded()
        val res = JSONObject(nativeSetTags(itemId, JSONArray(tags).toString()))
        bumpStateVersion()
        return res
    }

    fun setOcrText(itemId: String, ocrText: String): JSONObject {
        ensureLoaded()
        val res = JSONObject(nativeSetOcrText(itemId, ocrText))
        bumpStateVersion()
        return res
    }

    fun setDeviceName(deviceName: String): JSONObject {
        ensureLoaded()
        val clean = deviceName.trim()
        val res = JSONObject(nativeSetDeviceName(clean))
        if (res.optBoolean("ok", false)) {
            _status.update { current -> current?.copy(deviceName = clean) }
            bumpStateVersion()
        }
        return res
    }

    // A successful bridge call can still be refused, for example for a temporary Space share.
    internal fun pinApplied(response: JSONObject): Boolean =
        response.optBoolean("ok") && response.optJSONObject("data")?.optBoolean("changed") == true

    fun setPinned(itemId: String, pinned: Boolean): Boolean {
        ensureLoaded()
        val res = JSONObject(nativeSetPinned(itemId, pinned))
        bumpStateVersion()
        return pinApplied(res)
    }

    fun revokeDevice(deviceId: String, reason: String = "revoked from Android"): JSONObject {
        ensureLoaded()
        val res = JSONObject(nativeRevokeDevice(deviceId, reason))
        bumpStateVersion()
        return res
    }

    fun configureRelay(url: String?, token: String?): JSONObject {
        ensureLoaded()
        val trimmedUrl = url?.trim().orEmpty()
        val res = JSONObject(nativeConfigureRelay(trimmedUrl, token?.trim().orEmpty()))
        if (res.optBoolean("ok", false)) {
            _relayConfigured.value = trimmedUrl.isNotEmpty()
            _status.update { current -> current?.copy(relayConfigured = trimmedUrl.isNotEmpty()) }
            bumpStateVersion()
        }
        return res
    }

    fun captureOtp(request: OtpCaptureRequest): Result<PasteItem?> {
        return try {
            ensureLoaded()
            val resp = JSONObject(nativeCaptureOtp(request.toJson().toString()))
            if (!resp.optBoolean("ok", false)) {
                return Result.failure(RuntimeException(resp.optString("error", "Couldn’t read the code")))
            }
            val data = resp.optJSONObject("data")
            val item = data?.let { parsePasteItem(it) }
            if (item != null) bumpStateVersion()
            Result.success(item)
        } catch (e: UnsatisfiedLinkError) {
            Result.failure(RuntimeException("Codes aren’t available in this version", e))
        } catch (e: Exception) {
            Result.failure(e)
        }
    }

    internal fun markOtpUsed(itemId: String) {
        workspace("shelf.clip.action", JSONObject().put("action", "mark_otp_used").put("item_id", itemId))
    }

    fun consumeOtp(itemId: String, burn: Boolean = false): JSONObject {
        ensureLoaded()
        val res = JSONObject(nativeConsumeOtp(itemId, burn))
        if (res.optBoolean("ok", false)) bumpStateVersion()
        return res
    }

    fun dismissOtp(itemId: String, suppressSender: Boolean = false): JSONObject {
        ensureLoaded()
        val res = JSONObject(nativeDismissOtp(itemId, suppressSender))
        if (res.optBoolean("ok", false)) bumpStateVersion()
        return res
    }

    fun listActiveOtps(): List<PasteItem> {
        if (!libraryLoaded) return emptyList()
        return runCatching {
            val resp = JSONObject(nativeListActiveOtps())
            if (!resp.optBoolean("ok", false)) return emptyList()
            val arr = resp.optJSONArray("data") ?: return emptyList()
            (0 until arr.length()).map { parsePasteItem(arr.getJSONObject(it)) }
        }.getOrDefault(emptyList())
    }

    fun getOtpConfig(): OtpConfig? {
        if (!libraryLoaded) return null
        return runCatching {
            val resp = JSONObject(nativeGetOtpConfig())
            if (!resp.optBoolean("ok", false)) return null
            val data = resp.optJSONObject("data") ?: return null
            parseOtpConfig(data)
        }.getOrNull()
    }

    fun setOtpConfig(config: OtpConfig): Result<OtpConfig> {
        return try {
            ensureLoaded()
            val resp = JSONObject(nativeSetOtpConfig(config.toJson().toString()))
            if (!resp.optBoolean("ok", false)) {
                return Result.failure(RuntimeException(resp.optString("error", "Couldn't save the code settings")))
            }
            val data = resp.optJSONObject("data")
            bumpStateVersion()
            Result.success(if (data != null) parseOtpConfig(data) else config)
        } catch (e: UnsatisfiedLinkError) {
            Result.failure(RuntimeException("Code settings aren’t available in this version", e))
        } catch (e: Exception) {
            Result.failure(e)
        }
    }

    fun smartLensCounts(): Map<SmartLens, Int> {
        if (!libraryLoaded) return emptyMap()
        return runCatching {
            val resp = JSONObject(nativeSmartLensCounts())
            if (!resp.optBoolean("ok", false)) return emptyMap()
            parseSmartLensCounts(resp.optJSONObject("data"))
        }.getOrDefault(emptyMap())
    }

    private fun JSONObject.takeLong(key: String): Long? =
        if (has(key) && !isNull(key)) optLong(key) else null

    private fun JSONObject.optNonBlankString(key: String): String? =
        if (has(key) && !isNull(key)) optString(key).takeIf { it.isNotEmpty() && it != "null" } else null

    internal fun parsePasteItem(o: JSONObject): PasteItem {
        val tagsArr = o.optJSONArray("tags") ?: JSONArray()
        val tags = (0 until tagsArr.length()).map { tagsArr.getString(it) }
        return PasteItem(
            id = o.optString("id"),
            originDeviceId = o.optString("origin_device_id"),
            originDeviceName = o.optString("origin_device_name"),
            updatedMs = o.optLong("updated_ms"),
            primaryType = o.optString("primary_type"),
            previewText = o.optString("preview_text"),
            sourceAppName = o.optNonBlankString("source_app_name"),
            isCodeSnippet = o.optBoolean("is_code_snippet"),
            codeLanguage = o.optNonBlankString("code_language"),
            isPinned = o.optBoolean("is_pinned"),
            tags = tags,
            totalSizeBytes = o.optLong("total_size_bytes"),
            fileName = o.optNonBlankString("file_name"),
            blobCached = o.optBoolean("blob_cached", true),
            mimeType = o.optNonBlankString("mime_type"),
            clipboardHtml = o.optNonBlankString("clipboard_html"),
            createdMs = o.optLong("created_ms", o.optLong("updated_ms")),
            copiedMs = o.optLong("copied_ms", o.optLong("created_ms", o.optLong("updated_ms"))),
            copiedLogical = o.optLong("copied_logical"),
            keptOffline = o.optBoolean("kept_offline"),
            thumbnailB64 = o.optNonBlankString("thumbnail_b64"),
            ocrText = o.optNonBlankString("ocr_text"),
            urlTitle = o.optNonBlankString("url_title"),
            updatedDeviceId = o.optNonBlankString("updated_device_id"),
            expiresAtMs = o.takeLong("expires_at_ms"),
            otpInfo = parseOtpInfo(o.optJSONObject("otp_info")),
            smartLens = SmartLens.fromWire(o.optNonBlankString("smart_lens")),
            detectedEntities = parseDetectedEntities(o.optJSONArray("detected_entities")),
            ackedPeerIds = parseStringArray(o.optJSONArray("acked_peer_ids")).distinct(),
            gatedPeerIds = parseStringArray(o.optJSONArray("gated_peer_ids")).distinct(),
            imageFiles = imageFiles(o.optJSONArray("file_entries"), o.optNonBlankString("mime_type")),
            updatedLogical = o.optLong("updated_logical"),
            textSpilled = o.opt("text_spilled") as? Boolean,
            manifestSpilled = o.optBoolean("manifest_spilled")
        )
    }
}

internal fun imageFiles(entries: JSONArray?, itemMime: String?): List<IndexedValue<String>> {
    if (entries == null) return emptyList()
    val declaredImage = entries.length() == 1 && itemMime?.startsWith("image/") == true
    return (0 until entries.length()).mapNotNull { index ->
        val entry = entries.optJSONObject(index) ?: return@mapNotNull null
        val path = entry.optString("relative_path")
        if (!entry.optBoolean("is_dir") && (declaredImage || mimeForName(path).startsWith("image/"))) {
            IndexedValue(index, path)
        } else null
    }
}
