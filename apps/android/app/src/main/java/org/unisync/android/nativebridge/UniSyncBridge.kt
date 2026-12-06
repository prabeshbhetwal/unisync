package org.unisync.android.nativebridge

import kotlinx.coroutines.flow.MutableSharedFlow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.SharedFlow
import kotlinx.coroutines.flow.StateFlow
import org.json.JSONArray
import org.json.JSONObject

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
    val blobCached: Boolean
)

data class PeerInfo(
    val deviceId: String,
    val deviceName: String,
    val platform: String,
    val isSelf: Boolean,
    val connected: Boolean,
    val transportTier: String?
)

data class EngineStatus(
    val deviceId: String,
    val deviceName: String,
    val circleId: String,
    val circleEpoch: Long,
    val quicAddr: String,
    val irohNodeId: String?,
    val peers: List<PeerInfo>
)

interface NativeCallback {
    fun onRemotePasteReceived(itemJson: String)
    fun onStateChanged()
}

/**
 * Singleton JNI bridge wrapping the Rust `unisync-ffi` (`libunisync_ffi.so`) engine.
 */
object UniSyncBridge {
    @Volatile
    private var libraryLoaded = false

    private val _stateVersion = MutableStateFlow(0L)
    val stateVersion: StateFlow<Long> = _stateVersion

    private val _remotePastes = MutableSharedFlow<PasteItem>(extraBufferCapacity = 64)
    val remotePastes: SharedFlow<PasteItem> = _remotePastes

    /** Hash of the most recent remote write applied to Android ClipboardManager to prevent echo loops. */
    @Volatile
    var lastAppliedRemoteHash: Int = 0
    @Volatile
    var lastAppliedRemoteAtMs: Long = 0L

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

    private external fun nativeStart(
        dataDir: String,
        deviceName: String,
        port: Int,
        callback: NativeCallback
    ): String

    private external fun nativeStop(): String
    private external fun nativeGetStatus(): String
    private external fun nativeSearchItems(query: String, pinnedOnly: Boolean, limit: Int): String
    private external fun nativeCaptureText(
        text: String,
        html: String,
        sourceApp: String,
        isSensitive: Boolean
    ): String

    private external fun nativeCaptureImage(bytes: ByteArray, mimeType: String, sourceApp: String): String
    private external fun nativeCaptureFile(path: String, sourceApp: String): String
    private external fun nativePullBlob(itemId: String, outPath: String): String
    private external fun nativeStartPairing(qrMode: Boolean): String
    private external fun nativePairWithPin(addr: String, pin: String): String
    private external fun nativePairWithQr(uri: String): String
    private external fun nativeDeleteItem(itemId: String, localOnly: Boolean): String
    private external fun nativeSetPinned(itemId: String, pinned: Boolean): String
    private external fun nativeRevokeDevice(deviceId: String, reason: String): String
    private external fun nativeConfigureRelay(url: String, token: String): String

    fun start(dataDir: String, deviceName: String, port: Int = 14129): JSONObject {
        ensureLoaded()
        val cb = object : NativeCallback {
            override fun onRemotePasteReceived(itemJson: String) {
                runCatching {
                    val obj = JSONObject(itemJson)
                    val item = parsePasteItem(obj)
                    _remotePastes.tryEmit(item)
                }
            }

            override fun onStateChanged() {
                _stateVersion.value = _stateVersion.value + 1
            }
        }
        return JSONObject(nativeStart(dataDir, deviceName, port, cb))
    }

    fun stop() {
        if (!libraryLoaded) return
        nativeStop()
    }

    fun getStatus(): EngineStatus? {
        if (!libraryLoaded) return null
        val resp = JSONObject(nativeGetStatus())
        if (!resp.optBoolean("ok", false)) return null
        val d = resp.optJSONObject("data") ?: return null
        val peersArr = d.optJSONArray("peers") ?: JSONArray()
        val peers = (0 until peersArr.length()).map { i ->
            val p = peersArr.getJSONObject(i)
            PeerInfo(
                deviceId = p.optString("device_id"),
                deviceName = p.optString("device_name"),
                platform = p.optString("platform"),
                isSelf = p.optBoolean("is_self"),
                connected = p.optBoolean("connected"),
                transportTier = p.optString("transport_tier").takeIf { it.isNotEmpty() && it != "null" }
            )
        }
        return EngineStatus(
            deviceId = d.optString("device_id"),
            deviceName = d.optString("device_name"),
            circleId = d.optString("circle_id"),
            circleEpoch = d.optLong("circle_epoch"),
            quicAddr = d.optString("quic_addr"),
            irohNodeId = d.optString("iroh_node_id").takeIf { it.isNotEmpty() && it != "null" },
            peers = peers
        )
    }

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
        isSensitive: Boolean = false
    ): JSONObject {
        ensureLoaded()
        // Suppress immediate echo of a remote item UniSync just placed on Android's clipboard
        val now = System.currentTimeMillis()
        if (text.hashCode() == lastAppliedRemoteHash && (now - lastAppliedRemoteAtMs) < 3_000L) {
            return JSONObject().put("ok", true).put("suppressed", true)
        }
        val res = JSONObject(nativeCaptureText(text, html ?: "", sourceApp, isSensitive))
        _stateVersion.value = _stateVersion.value + 1
        return res
    }

    fun captureImage(bytes: ByteArray, mimeType: String, sourceApp: String = "Android"): JSONObject {
        ensureLoaded()
        val res = JSONObject(nativeCaptureImage(bytes, mimeType, sourceApp))
        _stateVersion.value = _stateVersion.value + 1
        return res
    }

    fun captureFile(path: String, sourceApp: String = "Android"): JSONObject {
        ensureLoaded()
        val res = JSONObject(nativeCaptureFile(path, sourceApp))
        _stateVersion.value = _stateVersion.value + 1
        return res
    }

    fun pullBlob(itemId: String, outPath: String): JSONObject {
        ensureLoaded()
        return JSONObject(nativePullBlob(itemId, outPath))
    }

    fun startPairing(qrMode: Boolean): JSONObject {
        ensureLoaded()
        return JSONObject(nativeStartPairing(qrMode))
    }

    fun pairWithPin(addr: String, pin: String): JSONObject {
        ensureLoaded()
        val res = JSONObject(nativePairWithPin(addr, pin))
        _stateVersion.value = _stateVersion.value + 1
        return res
    }

    fun pairWithQr(uri: String): JSONObject {
        ensureLoaded()
        val res = JSONObject(nativePairWithQr(uri))
        _stateVersion.value = _stateVersion.value + 1
        return res
    }

    fun deleteItem(itemId: String, localOnly: Boolean = false): JSONObject {
        ensureLoaded()
        val res = JSONObject(nativeDeleteItem(itemId, localOnly))
        _stateVersion.value = _stateVersion.value + 1
        return res
    }

    fun setPinned(itemId: String, pinned: Boolean): JSONObject {
        ensureLoaded()
        val res = JSONObject(nativeSetPinned(itemId, pinned))
        _stateVersion.value = _stateVersion.value + 1
        return res
    }

    fun revokeDevice(deviceId: String, reason: String = "revoked from Android"): JSONObject {
        ensureLoaded()
        val res = JSONObject(nativeRevokeDevice(deviceId, reason))
        _stateVersion.value = _stateVersion.value + 1
        return res
    }

    fun configureRelay(url: String?, token: String?): JSONObject {
        ensureLoaded()
        return JSONObject(nativeConfigureRelay(url ?: "", token ?: ""))
    }

    private fun parsePasteItem(o: JSONObject): PasteItem {
        val tagsArr = o.optJSONArray("tags") ?: JSONArray()
        val tags = (0 until tagsArr.length()).map { tagsArr.getString(it) }
        return PasteItem(
            id = o.optString("id"),
            originDeviceId = o.optString("origin_device_id"),
            originDeviceName = o.optString("origin_device_name"),
            updatedMs = o.optLong("updated_ms"),
            primaryType = o.optString("primary_type"),
            previewText = o.optString("preview_text"),
            sourceAppName = o.optString("source_app_name").takeIf { it.isNotEmpty() && it != "null" },
            isCodeSnippet = o.optBoolean("is_code_snippet"),
            codeLanguage = o.optString("code_language").takeIf { it.isNotEmpty() && it != "null" },
            isPinned = o.optBoolean("is_pinned"),
            tags = tags,
            totalSizeBytes = o.optLong("total_size_bytes"),
            fileName = o.optString("file_name").takeIf { it.isNotEmpty() && it != "null" },
            blobCached = o.optBoolean("blob_cached", true)
        )
    }
}
