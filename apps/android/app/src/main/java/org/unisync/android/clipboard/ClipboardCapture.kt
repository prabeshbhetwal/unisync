package org.unisync.android.clipboard

import android.content.ClipData
import android.content.ClipDescription
import android.content.ClipboardManager
import android.content.Context
import android.content.Intent
import android.net.Uri
import android.provider.OpenableColumns
import android.util.LruCache
import androidx.core.content.IntentCompat
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext
import org.json.JSONObject
import org.unisync.android.nativebridge.UniSyncBridge
import org.unisync.android.service.UniSyncForegroundService
import org.unisync.android.ui.theme.UniSyncPrefs
import java.io.File
import java.io.FileNotFoundException
import java.nio.charset.StandardCharsets
import java.nio.file.Files
import java.security.MessageDigest

internal data class ClipText(val text: String, val html: String? = null)

internal data class CapturePayload(
    val attachments: List<Uri>,
    val text: List<ClipText>,
    val advertisedTypes: List<String>,
    val timestamp: Long = 0,
    val sensitive: Boolean = false,
    val contentHash: String = ""
)

internal enum class CaptureResult(val message: String) {
    CAPTURED("Added to UniSync"),
    ALREADY_CAPTURED("This clipboard is already in UniSync"),
    EMPTY("No readable clipboard content. Try Share → UniSync in the source app."),
    SKIPPED("UniSync copies and clips marked sensitive are skipped"),
    UNREADABLE("Couldn't read the attachment. Share the original through Share → UniSync."),
    UNAVAILABLE("UniSync is unavailable. Open the app and try again."),
    FAILED("Couldn't add this clip to UniSync")
}

internal const val SENSITIVE_EXTRA = "android.content.extra.IS_SENSITIVE"
internal const val OWN_CLIP_EXTRA = "org.unisync.android.clipboard.OWN_CLIP"
private const val MAX_IMAGE_BYTES = 16L * 1024 * 1024

internal fun clipboardManager(context: Context): ClipboardManager =
    context.getSystemService(ClipboardManager::class.java)

internal fun ClipDescription.shouldSkipCapture(): Boolean =
    extras?.run { getBoolean(OWN_CLIP_EXTRA) || getBoolean(SENSITIVE_EXTRA) } == true

private fun ClipDescription.types(): List<String> =
    (0 until mimeTypeCount).map(::getMimeType)

internal fun computePayloadHash(attachments: List<Uri>, text: List<ClipText>): String {
    if (attachments.isEmpty() && text.isEmpty()) return ""
    val digest = MessageDigest.getInstance("SHA-256")
    for (uri in attachments) {
        digest.update("U:".toByteArray(StandardCharsets.UTF_8))
        digest.update(uri.toString().toByteArray(StandardCharsets.UTF_8))
        digest.update(0)
    }
    for (entry in text) {
        digest.update("T:".toByteArray(StandardCharsets.UTF_8))
        digest.update(entry.text.toByteArray(StandardCharsets.UTF_8))
        digest.update(0)
        if (!entry.html.isNullOrEmpty()) {
            digest.update("H:".toByteArray(StandardCharsets.UTF_8))
            digest.update(entry.html.toByteArray(StandardCharsets.UTF_8))
            digest.update(0)
        }
    }
    return digest.digest().joinToString("") { "%02x".format(it) }
}

internal fun computeClipHash(clip: ClipData): String {
    val payload = capturePayload(clip)
    return payload.contentHash
}

/**
 * Tracks Samsung One UI (and similar OEM) clipboards that report `ClipDescription.timestamp == 0`.
 * Records the first monotonic timestamp when a given zero-timestamp clip content hash was observed
 * so incoming remote pastes can safely compare recency instead of being permanently blocked.
 */
internal object ZeroTimestampTracker {
    private val lock = Any()
    private val observedAtByHash = LruCache<String, Long>(32)

    fun resetForTesting() {
        synchronized(lock) {
            observedAtByHash.evictAll()
        }
    }

    fun observeIfNew(context: Context, contentHash: String, nowMs: Long = System.currentTimeMillis()): Long {
        if (contentHash.isEmpty()) return 0L
        synchronized(lock) {
            observedAtByHash.get(contentHash)?.let { return it }
            val persistedHash = UniSyncPrefs.lastObservedZeroTsHash(context)
            val persistedMs = UniSyncPrefs.lastObservedZeroTsMs(context)
            if (persistedHash == contentHash && persistedMs > 0L) {
                observedAtByHash.put(contentHash, persistedMs)
                return persistedMs
            }
            observedAtByHash.put(contentHash, nowMs)
            UniSyncPrefs.setLastObservedZeroTs(context, contentHash, nowMs)
            return nowMs
        }
    }

    fun firstObservedMs(
        context: Context,
        contentHash: String,
        nowMs: Long = System.currentTimeMillis(),
        recordIfMissing: Boolean
    ): Long? {
        if (contentHash.isEmpty()) return null
        synchronized(lock) {
            observedAtByHash.get(contentHash)?.let { return it }
            val persistedHash = UniSyncPrefs.lastObservedZeroTsHash(context)
            val persistedMs = UniSyncPrefs.lastObservedZeroTsMs(context)
            if (persistedHash == contentHash && persistedMs > 0L) {
                observedAtByHash.put(contentHash, persistedMs)
                return persistedMs
            }
            if (recordIfMissing) {
                observedAtByHash.put(contentHash, nowMs)
                UniSyncPrefs.setLastObservedZeroTs(context, contentHash, nowMs)
            }
            return null
        }
    }
}

internal fun capturePayload(
    clip: ClipData?,
    sharedUris: List<Uri> = emptyList(),
    sharedText: ClipText? = null,
    declaredType: String? = null,
    timestamp: Long = 0
): CapturePayload {
    val uris = sharedUris.toMutableList()
    val texts = mutableListOf<ClipText>()
    if (sharedText != null) texts += sharedText
    for (index in 0 until (clip?.itemCount ?: 0)) {
        val item = checkNotNull(clip).getItemAt(index)
        val uri = item.uri
        if (uri != null && !uri.isWebLink()) {
            uris += uri
        } else {
            val text = uri?.toString() ?: item.text?.toString()
            if (!text.isNullOrBlank()) texts += ClipText(text, item.htmlText)
        }
    }
    val attachments = uris.filterNot { it.isWebLink() }.distinct()
    val links = sharedUris.filter { it.isWebLink() }.map { ClipText(it.toString()) }
    val finalText = if (attachments.isEmpty()) {
        (texts + links).filter { it.text.isNotBlank() }
            .groupBy { it.text }.values.map { variants -> variants.firstOrNull { it.html != null } ?: variants.first() }
    } else {
        emptyList()
    }
    return CapturePayload(
        attachments = attachments,
        text = finalText,
        advertisedTypes = (listOfNotNull(declaredType) + clip?.description?.types().orEmpty()).distinct(),
        timestamp = timestamp,
        contentHash = computePayloadHash(attachments, finalText)
    )
}

private fun Uri.isWebLink(): Boolean =
    scheme.equals("https", true) || scheme.equals("http", true) || scheme.equals("ftp", true)

internal fun Intent.sharePayload(): CapturePayload {
    val streams = when (action) {
        Intent.ACTION_SEND -> listOfNotNull(
            IntentCompat.getParcelableExtra(this, Intent.EXTRA_STREAM, Uri::class.java) ?: data
        )
        Intent.ACTION_SEND_MULTIPLE ->
            IntentCompat.getParcelableArrayListExtra(this, Intent.EXTRA_STREAM, Uri::class.java).orEmpty()
        else -> emptyList()
    }
    val text = getCharSequenceExtra(Intent.EXTRA_TEXT)?.toString()?.let {
        ClipText(it, getStringExtra(Intent.EXTRA_HTML_TEXT))
    }
    return capturePayload(clipData, streams, text, type).copy(
        sensitive = getBooleanExtra(SENSITIVE_EXTRA, false) || clipData?.description?.shouldSkipCapture() == true
    )
}

internal object ClipboardCapture {
    private val captureLock = Mutex()
    private val capturedRevisions = LruCache<Long, Unit>(32)

    internal fun resetCacheForTesting() {
        capturedRevisions.evictAll()
        ZeroTimestampTracker.resetForTesting()
    }

    private fun alreadyCapturedByTimestamp(context: Context, timestamp: Long): Boolean {
        if (timestamp <= 0L) return false
        return capturedRevisions.get(timestamp) != null ||
            UniSyncPrefs.lastCapturedTimestamp(context) == timestamp
    }

    private fun alreadyCapturedPayload(context: Context, payload: CapturePayload): Boolean {
        if (alreadyCapturedByTimestamp(context, payload.timestamp)) return true
        // Samsung One UI fallback: when timestamp == 0, deduplicate against the last persisted hash.
        if (payload.timestamp <= 0L && payload.contentHash.isNotEmpty()) {
            val savedTs = UniSyncPrefs.lastCapturedTimestamp(context)
            val savedHash = UniSyncPrefs.lastCapturedHash(context)
            if (savedTs == 0L && savedHash == payload.contentHash) return true
        }
        return false
    }

    internal fun recordCaptured(context: Context, timestamp: Long, contentHash: String) {
        if (timestamp > 0L) {
            capturedRevisions.put(timestamp, Unit)
        }
        UniSyncPrefs.setLastCaptured(context, timestamp.coerceAtLeast(0L), contentHash)
    }

    suspend fun cleanupImports() = withContext(Dispatchers.IO) {
        captureLock.withLock { UniSyncBridge.cleanupClipboardImports() }
    }

    /**
     * Read on the focus/IME callback. Provider and engine I/O happen off the main thread.
     * Checks persisted timestamp BEFORE calling `manager.primaryClip` to avoid cold-start
     * Android 12–15 "UniSync pasted from…" privacy toast spam.
     */
    fun read(context: Context): Pair<CapturePayload?, CaptureResult> {
        return runCatching {
            val manager = clipboardManager(context)
            val description = manager.primaryClipDescription ?: return null to CaptureResult.EMPTY
            if (description.shouldSkipCapture()) return null to CaptureResult.SKIPPED
            if (alreadyCapturedByTimestamp(context, description.timestamp)) {
                return null to CaptureResult.ALREADY_CAPTURED
            }
            val clip = manager.primaryClip ?: return null to CaptureResult.EMPTY
            if (clip.description.shouldSkipCapture()) return null to CaptureResult.SKIPPED
            val payload = capturePayload(clip, timestamp = clip.description.timestamp)
            if (payload.timestamp <= 0L && payload.contentHash.isNotEmpty()) {
                ZeroTimestampTracker.observeIfNew(context, payload.contentHash)
                if (alreadyCapturedPayload(context, payload)) {
                    return null to CaptureResult.ALREADY_CAPTURED
                }
            }
            payload to CaptureResult.EMPTY
        }.getOrDefault(null to CaptureResult.EMPTY)
    }

    suspend fun retryEmptyRead(
        context: Context,
        initial: Pair<CapturePayload?, CaptureResult>,
        canRead: () -> Boolean
    ): Pair<CapturePayload?, CaptureResult> {
        if (initial.first != null || initial.second != CaptureResult.EMPTY || !canRead()) return initial
        delay(120)
        return if (canRead()) read(context) else initial
    }

    suspend fun capture(context: Context, payload: CapturePayload, source: String): CaptureResult =
        withContext(Dispatchers.IO) {
            if (payload.sensitive) return@withContext CaptureResult.SKIPPED
            if (payload.attachments.isEmpty() && payload.text.isEmpty()) return@withContext CaptureResult.EMPTY
            if (!UniSyncForegroundService.awaitEngine()) return@withContext CaptureResult.UNAVAILABLE
            captureLock.withLock {
                if (alreadyCapturedPayload(context, payload)) {
                    return@withLock CaptureResult.ALREADY_CAPTURED
                }
                val result = try {
                    if (payload.attachments.isEmpty()) {
                        engineResult(payload.text.map { UniSyncBridge.captureText(it.text, it.html, source) })
                    } else {
                        captureAttachments(context, payload, source)
                    }
                } catch (e: CancellationException) {
                    throw e
                } catch (_: Exception) {
                    CaptureResult.FAILED
                }
                if (result == CaptureResult.CAPTURED || result == CaptureResult.SKIPPED) {
                    recordCaptured(context, payload.timestamp, payload.contentHash)
                }
                result
            }
        }

    private fun captureAttachments(context: Context, payload: CapturePayload, source: String): CaptureResult {
        // The engine keeps files above its cache threshold as local references. Stage them in filesDir.
        val root = File(context.filesDir, "clipboard-imports").apply { mkdirs() }
        val stage = Files.createTempDirectory(root.toPath(), "capture-").toFile()
        val retained = mutableSetOf<String>()
        var canDiscardStaging = true
        try {
            val staged = try {
                payload.attachments.map { stageAttachment(context, it, payload.advertisedTypes, stage) }
            } catch (_: Exception) {
                return CaptureResult.UNREADABLE
            }
            val attachment = staged.singleOrNull()
            if (attachment != null &&
                (attachment.mimeType.startsWith("image/") || attachment.mimeType == "application/octet-stream")
            ) {
                // Pass staged file path straight to Rust (`nativeCaptureImageFile`) to avoid
                // allocating a duplicate multi-megabyte ByteArray on the JVM heap.
                val imageMime = desktopImageMimeForFile(attachment.file)
                if (imageMime != null) {
                    return engineResult(
                        listOf(UniSyncBridge.captureImageFile(attachment.file.absolutePath, imageMime, source))
                    )
                }
            }
            // If JNI fails after committing, let maintenance check the persisted
            // source paths before it removes anything from this stage.
            canDiscardStaging = false
            val response = UniSyncBridge.captureFiles(staged.map { it.file.absolutePath }, source)
            val paths = response.optJSONObject("data")?.optJSONArray("retained_paths")
            if (paths != null) {
                for (i in 0 until paths.length()) retained += paths.getString(i)
            }
            canDiscardStaging = response.optBoolean("ok") &&
                (paths != null || response.optJSONObject("data")?.optBoolean("suppressed") == true)
            return engineResult(listOf(response))
        } finally {
            if (canDiscardStaging) {
                stage.listFiles()?.filterNot { it.absolutePath in retained }?.forEach { it.delete() }
                if (retained.isEmpty()) stage.delete()
            }
        }
    }

    internal fun stageAttachment(context: Context, uri: Uri, advertised: List<String>, stage: File): LocalAttachment {
        val resolver = context.contentResolver
        // Only Android-granted content URIs are accepted from other apps.
        require(uri.scheme == "content" && uri.authority?.substringAfter('@') != fileProviderAuthority(context))
        val name = runCatching {
            resolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME), null, null, null)
                ?.use { if (it.moveToFirst()) it.getString(0) else null }
        }.getOrNull()
        val providerType = runCatching { resolver.getType(uri) }.getOrNull()
        val offered = runCatching { resolver.getStreamTypes(uri, "*/*").orEmpty().mapNotNull(::concreteMime) }
            .getOrDefault(emptyList())
        val typed = advertised.firstNotNullOfOrNull { concreteMime(it)?.takeIf(offered::contains) }
        val raw = if (typed == null) {
            try {
                resolver.openInputStream(uri)
            } catch (_: FileNotFoundException) {
                null
            }
        } else null
        val mime = typed ?: incomingMime(providerType.takeIf { raw != null }, offered, name, advertised)
        val stream = raw ?: resolver.openTypedAssetFileDescriptor(uri, mime, null)?.createInputStream()
            ?: throw FileNotFoundException()
        val fileName = attachmentName(name, "attachment", mime)
        var file = File(stage, fileName)
        var suffix = 2
        while (file.exists()) {
            val extension = File(fileName).extension
            val base = if (extension.isEmpty()) fileName else fileName.removeSuffix(".$extension")
            file = File(stage, "$base (${suffix++})" + extension.takeIf { it.isNotEmpty() }?.let { ".$it" }.orEmpty())
        }
        stream.use { bytes -> file.outputStream().use { bytes.copyTo(it, bufferSize = 256 * 1024) } }
        return LocalAttachment(file, mime)
    }

    private fun engineResult(results: List<JSONObject>): CaptureResult = when {
        results.any { !it.optBoolean("ok") } -> CaptureResult.FAILED
        results.all { it.optJSONObject("data")?.optBoolean("suppressed") == true } -> CaptureResult.SKIPPED
        else -> CaptureResult.CAPTURED
    }
}

/** Inspects only the 16-byte image header without loading the full image into the JVM heap. */
internal fun desktopImageMimeForFile(file: File): String? {
    if (file.length() !in 1..MAX_IMAGE_BYTES) return null
    val header = ByteArray(16)
    val count = file.inputStream().use { it.read(header) }
    return desktopImageMime(header.copyOf(count.coerceAtLeast(0)))
}

/** Leave unsupported images on the file path so their original data and animation survive. */
internal fun desktopImageBytes(file: File): Pair<ByteArray, String>? {
    val mime = desktopImageMimeForFile(file) ?: return null
    return file.readBytes() to mime
}

internal fun desktopImageMime(header: ByteArray): String? = when {
    header.size >= 8 && header.copyOf(8).contentEquals(byteArrayOf(-119, 80, 78, 71, 13, 10, 26, 10)) -> "image/png"
    header.size >= 3 && header[0] == (-1).toByte() && header[1] == (-40).toByte() && header[2] == (-1).toByte() -> "image/jpeg"
    header.size >= 4 && (header.copyOf(4).contentEquals(byteArrayOf(73, 73, 42, 0)) ||
        header.copyOf(4).contentEquals(byteArrayOf(77, 77, 0, 42))) -> "image/tiff"
    header.size >= 2 && header[0] == 66.toByte() && header[1] == 77.toByte() -> "image/bmp"
    else -> null
}

private fun concreteMime(mime: String?): String? =
    mime?.substringBefore(';')?.trim()?.lowercase()?.takeIf {
        '/' in it && '*' !in it && it !in listOf("application/octet-stream", "text/uri-list", "vnd.android.document/directory")
    }

internal fun incomingMime(provider: String?, streams: List<String>, name: String?, advertised: List<String>): String {
    val offered = streams.mapNotNull(::concreteMime)
    val requested = advertised.mapNotNull(::concreteMime).distinct()
    return concreteMime(provider)
        ?: requested.firstOrNull(offered::contains)
        ?: offered.firstOrNull()
        ?: concreteMime(mimeForName(name.orEmpty()))
        ?: requested.singleOrNull()
        ?: "application/octet-stream"
}
