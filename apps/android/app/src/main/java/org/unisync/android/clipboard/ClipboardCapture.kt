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
import org.unisync.android.nativebridge.PasteItem
import org.unisync.android.nativebridge.UniSyncBridge
import org.unisync.android.service.UniSyncForegroundService
import org.unisync.android.ui.theme.UniSyncPrefs
import java.io.File
import java.io.FileNotFoundException
import java.io.InputStream
import java.nio.charset.StandardCharsets
import java.nio.file.Files
import java.security.MessageDigest
import kotlin.UnsupportedOperationException

internal data class ClipText(val text: String, val html: String? = null)

internal data class CapturePayload(
    val attachments: List<Uri>,
    val text: List<ClipText>,
    val advertisedTypes: List<String>,
    val timestamp: Long = 0,
    val sensitive: Boolean = false,
    val fromShare: Boolean = false,
    val contentHash: String = "",
    /** Text that came with [attachments]. */
    val caption: String = "",
    val teamOnly: Boolean = false
)

internal enum class CaptureResult(val message: String) {
    CAPTURED("Added to UniSync"),
    ALREADY_CAPTURED("This clipboard is already in UniSync"),
    EMPTY("No readable clipboard content. Try Share → UniSync in the source app."),
    SKIPPED("UniSync copies and clips marked sensitive are skipped"),
    PAUSED("Automatic clipboard capture paused"),
    UNREADABLE("Couldn't read the attachment. Share the original through Share → UniSync."),
    NO_SPACE("Not enough space on this phone to add this"),
    SYNC_OFF("Sync is off. Turn it on in UniSync, then try again."),
    UNAVAILABLE("UniSync is unavailable. Open the app and try again."),
    FAILED("Couldn't add this clip to UniSync")
}

internal const val SENSITIVE_EXTRA = "android.content.extra.IS_SENSITIVE"
internal const val OWN_CLIP_EXTRA = "org.unisync.android.clipboard.OWN_CLIP"
internal const val MAX_IMAGE_BYTES = 16L * 1024 * 1024

internal fun clipboardManager(context: Context): ClipboardManager =
    checkNotNull(context.getSystemService(ClipboardManager::class.java)) { "Clipboard service unavailable" }

internal fun ClipDescription.shouldSkipCapture(): Boolean =
    extras?.run { getBoolean(OWN_CLIP_EXTRA) || getBoolean(SENSITIVE_EXTRA) } == true

private fun Intent.shouldSkipCapture(): Boolean = runCatching {
    getBooleanExtra(SENSITIVE_EXTRA, false) || getBooleanExtra(OWN_CLIP_EXTRA, false) ||
        clipData?.description?.shouldSkipCapture() == true
}.getOrDefault(true)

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
    val types = (listOfNotNull(declaredType) + clip?.description?.types().orEmpty()).toMutableList()
    if (sharedText != null) texts += sharedText
    for (index in 0 until (clip?.itemCount ?: 0)) {
        val item = checkNotNull(clip).getItemAt(index)
        // Android can grant the data URI of a clipboard Intent, too. Never launch the
        // Intent, follow arbitrary extras, or reinterpret a text string as a URI.
        val imageIntent = item.intent?.takeIf {
            item.uri == null && it.data?.scheme == "content" &&
                (it.type?.startsWith("image/", ignoreCase = true) == true || clip.description.hasMimeType("image/*"))
        }
        if (imageIntent?.shouldSkipCapture() == true) {
            return CapturePayload(emptyList(), emptyList(), emptyList(), sensitive = true)
        }
        imageIntent?.type?.let { types += it }
        val uri = item.uri ?: imageIntent?.data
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
        advertisedTypes = types.distinct(),
        timestamp = timestamp,
        contentHash = computePayloadHash(attachments, finalText),
        caption = if (attachments.isEmpty()) "" else texts.firstOrNull { it.text.isNotBlank() }?.text.orEmpty().trim()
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
    val payload = capturePayload(clipData, streams, text, type)
    return payload.copy(fromShare = true, sensitive = payload.sensitive || shouldSkipCapture())
}

/** The record and its ticket always belong to the same capture request. */
internal data class ShareCaptureDetails(val item: PasteItem, val ticket: String?)

internal class ShareBatch(val records: List<ShareCaptureDetails>, val teamOnly: Boolean = false) {
    init { require(records.isNotEmpty()) }

    val itemIds = records.map { it.item.id }
    val editable = records.all { it.ticket != null }
}

internal data class CaptureOutcome(val result: CaptureResult, val details: ShareBatch? = null)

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

    internal fun alreadyCapturedPayload(context: Context, payload: CapturePayload, imageHash: String? = null): Boolean {
        if (alreadyCapturedByTimestamp(context, payload.timestamp)) return true
        // Samsung One UI fallback: when timestamp == 0, deduplicate against the last persisted hash.
        if (payload.timestamp <= 0L && payload.contentHash.isNotEmpty()) {
            val savedTs = UniSyncPrefs.lastCapturedTimestamp(context)
            val savedHash = UniSyncPrefs.lastCapturedHash(context)
            if (savedTs == 0L && savedHash == payload.contentHash) {
                // Gallery can reuse a URI. A known byte hash must match a known
                // prior hash, even when the previous read was in the foreground.
                val previous = UniSyncPrefs.lastImageHash(context)
                return imageHash == null || previous == imageHash
            }
        }
        return false
    }

    internal fun recordCaptured(context: Context, timestamp: Long, contentHash: String, imageHash: String? = null) {
        if (timestamp > 0L) {
            capturedRevisions.put(timestamp, Unit)
        }
        UniSyncPrefs.setLastCaptured(context, timestamp.coerceAtLeast(0L), contentHash, imageHash)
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
            // A skipped password still counts as this phone's newest copy.
            if (description.extras?.getBoolean(OWN_CLIP_EXTRA) != true) LastLocalCopy.note(description.timestamp)
            if (description.shouldSkipCapture()) return null to CaptureResult.SKIPPED
            if (alreadyCapturedByTimestamp(context, description.timestamp)) {
                return null to CaptureResult.ALREADY_CAPTURED
            }
            val clip = manager.primaryClip ?: return null to CaptureResult.EMPTY
            if (clip.description.shouldSkipCapture()) return null to CaptureResult.SKIPPED
            val payload = capturePayload(clip, timestamp = clip.description.timestamp)
            if (payload.sensitive || RecentClipboardWrites.matches(clip, payload)) return null to CaptureResult.SKIPPED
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

    suspend fun capture(
        context: Context,
        payload: CapturePayload,
        source: String,
        canCapture: () -> Boolean = { true }
    ): CaptureResult = importPayload(context, payload, source, null, null, canCapture)

    // The app does not inherit the shell's transient Gallery URI grant. A prepared
    // image has already been copied into app-private storage and verified by header.
    internal suspend fun importPayload(
        context: Context,
        payload: CapturePayload,
        source: String,
        preparedImage: LocalAttachment?,
        imageHash: String?,
        canCapture: () -> Boolean
    ): CaptureResult = captureOutcome(context, payload, source, preparedImage, imageHash, canCapture).result

    suspend fun captureForShare(context: Context, payload: CapturePayload): CaptureOutcome =
        captureOutcome(context, payload, "Android Share", null, null) { true }

    private suspend fun captureOutcome(
        context: Context,
        payload: CapturePayload,
        source: String,
        preparedImage: LocalAttachment?,
        imageHash: String?,
        canCapture: () -> Boolean
    ): CaptureOutcome =
        withContext(Dispatchers.IO) {
            if (payload.sensitive) return@withContext CaptureOutcome(CaptureResult.SKIPPED)
            if (payload.attachments.isEmpty() && payload.text.isEmpty()) return@withContext CaptureOutcome(CaptureResult.EMPTY)
            if (!UniSyncForegroundService.awaitEngine()) return@withContext CaptureOutcome(CaptureResult.UNAVAILABLE)
            captureLock.withLock {
                // The keyboard or automatic sync setting can change during engine startup.
                if (!canCapture()) return@withLock CaptureOutcome(CaptureResult.PAUSED)
                // A Share intent is a fresh user action. Some galleries reuse the
                // same URI for different images, even on timestamp-less devices.
                if (!payload.fromShare && alreadyCapturedPayload(context, payload, imageHash)) {
                    return@withLock CaptureOutcome(CaptureResult.ALREADY_CAPTURED)
                }
                var capturedImageHash = imageHash
                val outcome = try {
                    when {
                        preparedImage != null -> captureImage(preparedImage, source, payload)
                        payload.attachments.isNotEmpty() -> captureAttachments(context, payload, source, canCapture) {
                            capturedImageHash = it
                        }
                        else -> engineResult(
                            payload.text.map { UniSyncBridge.captureText(it.text, it.html, source, teamOnly = payload.teamOnly) },
                            recordShare = payload.fromShare
                        )
                    }
                } catch (e: CancellationException) {
                    throw e
                } catch (_: Exception) {
                    CaptureOutcome(CaptureResult.FAILED)
                }
                if (!payload.fromShare && (outcome.result == CaptureResult.CAPTURED || outcome.result == CaptureResult.SKIPPED)) {
                    recordCaptured(context, payload.timestamp, payload.contentHash, capturedImageHash)
                }
                outcome
            }
        }

    private fun captureImage(image: LocalAttachment, source: String, payload: CapturePayload): CaptureOutcome =
        engineResult(
            listOf(UniSyncBridge.captureImageFile(image.file.absolutePath, image.mimeType, source, payload.teamOnly)),
            recordShare = payload.fromShare
        )

    private fun captureAttachments(
        context: Context,
        payload: CapturePayload,
        source: String,
        canCapture: () -> Boolean,
        onImageHash: (String) -> Unit
    ): CaptureOutcome {
        if (notEnoughSpace(context, payload.attachments) != null) return CaptureOutcome(CaptureResult.NO_SPACE)
        // The engine keeps files above its cache threshold as local references. Stage them in filesDir.
        val root = File(context.filesDir, "clipboard-imports").apply { mkdirs() }
        val stage = Files.createTempDirectory(root.toPath(), "capture-").toFile()
        val retained = mutableSetOf<String>()
        var canDiscardStaging = true
        try {
            val staged = try {
                payload.attachments.map { stageAttachment(context, it, payload.advertisedTypes, stage) }
            } catch (_: Exception) {
                return CaptureOutcome(CaptureResult.UNREADABLE)
            }
            // A slow provider can outlive the user's opt-in. Discard the stage without
            // recording the revision so the user can still share the same image later.
            if (!canCapture()) return CaptureOutcome(CaptureResult.PAUSED)
            singleDesktopImage(staged)?.let { image ->
                if (!payload.fromShare && payload.timestamp == 0L && UniSyncPrefs.shizukuCapture(context)) {
                    val digest = MessageDigest.getInstance("SHA-256")
                    image.file.inputStream().use { input ->
                        val buffer = ByteArray(64 * 1024)
                        while (true) {
                            val n = input.read(buffer)
                            if (n < 0) break
                            digest.update(buffer, 0, n)
                        }
                    }
                    onImageHash(digest.digest().joinToString("") { "%02x".format(it) })
                    if (!canCapture()) return CaptureOutcome(CaptureResult.PAUSED)
                }
                // Pass staged file path straight to Rust (`nativeCaptureImageFile`) to avoid
                // allocating a duplicate multi-megabyte ByteArray on the JVM heap.
                return captureImage(image, source, payload)
            }
            // If JNI fails after committing, let maintenance check the persisted
            // source paths before it removes anything from this stage.
            canDiscardStaging = false
            val response = UniSyncBridge.captureFiles(staged.map { it.file.absolutePath }, source, payload.teamOnly)
            val paths = response.optJSONObject("data")?.optJSONArray("retained_paths")
            if (paths != null) {
                for (i in 0 until paths.length()) retained += paths.getString(i)
            }
            canDiscardStaging = response.optBoolean("ok") &&
                (paths != null || response.optJSONObject("data")?.optBoolean("suppressed") == true)
            return engineResult(listOf(response), recordShare = payload.fromShare)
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
        val authority = uri.authority?.substringAfterLast('@')
        require(uri.scheme == "content" && !authority.isNullOrBlank() && authority != fileProviderAuthority(context))
        val name = runCatching {
            resolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME), null, null, null)
                ?.use { if (it.moveToFirst()) it.getString(0) else null }
        }.getOrNull()
        val providerType = runCatching { resolver.getType(uri) }.getOrNull()
        val offered = runCatching { resolver.getStreamTypes(uri, "*/*").orEmpty().mapNotNull(::concreteMime) }
            .getOrDefault(emptyList())
        val imageProvider = providerType?.startsWith("image/", ignoreCase = true) == true
        // Mixed clips may advertise a document and its thumbnail. Keep the document's
        // requested type available instead of converting the whole selection to previews.
        val imageRequested = imageProvider || (
            advertised.any { it.startsWith("image/", ignoreCase = true) } &&
                advertised.mapNotNull(::concreteMime).all { it.startsWith("image/") }
            )
        val candidates = if (imageRequested) offered.filter { it.startsWith("image/") } else offered
        val requested = advertised.firstNotNullOfOrNull { concreteMime(it)?.takeIf(candidates::contains) }
        // Honour explicit image representations (e.g. a Gallery JPEG backed by HEIC).
        // With no explicit request keep original images, including animated formats.
        val preferred = when {
            requested != null -> requested
            imageProvider -> null
            imageRequested -> candidates.firstOrNull()
            else -> null
        }
        fun openTyped(type: String) = tryOpenStream {
            val descriptor = try {
                resolver.openTypedAssetFileDescriptor(uri, type, null)
            } catch (_: IllegalArgumentException) {
                // Some providers reject unknown MIME filters this way.
                null
            } ?: return@tryOpenStream null
            try {
                descriptor.createInputStream() // The stream owns the descriptor on success.
            } catch (error: Exception) {
                descriptor.close()
                throw error
            }
        }
        val typed = preferred?.let(::openTyped)
        val raw = if (typed == null) tryOpenStream { resolver.openInputStream(uri) } else null
        val mime = if (typed != null) checkNotNull(preferred) else incomingMime(
            providerType.takeIf { raw != null || (imageProvider && candidates.isEmpty()) },
            candidates, name, advertised
        )
        val stream = typed ?: raw
            ?: mime.takeUnless { it == preferred }?.let(::openTyped)
            ?: (if (imageRequested) openTyped("image/*") else null)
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

    internal fun engineResult(results: List<JSONObject>, recordShare: Boolean): CaptureOutcome {
        val result = when {
            results.any { !it.optBoolean("ok") } -> CaptureResult.FAILED
            results.all { it.optJSONObject("data")?.optBoolean("suppressed") == true } -> CaptureResult.SKIPPED
            else -> CaptureResult.CAPTURED
        }
        if (!recordShare || result != CaptureResult.CAPTURED) return CaptureOutcome(result)
        val records = extractShareDetails(results) ?: return CaptureOutcome(CaptureResult.FAILED)
        // An OTP requires its own explicit action. Keep the batch local instead of forwarding a subset.
        if (results.size > 1 && records.any { it.item.isOtp }) {
            return CaptureOutcome(CaptureResult.CAPTURED)
        }
        // Issuing a new ticket invalidates the prior one for that ID. Keep the
        // first position in the share but use the latest record and ticket.
        return CaptureOutcome(result, ShareBatch(records.associateBy { it.item.id }.values.toList()))
    }

    private fun extractShareDetails(results: List<JSONObject>): List<ShareCaptureDetails>? {
        val records = results.mapNotNull { response ->
            if (!response.optBoolean("ok")) return null
            val data = response.optJSONObject("data") ?: return null
            if (data.optBoolean("suppressed")) return@mapNotNull null
            val id = data.opt("id") as? String ?: return null
            if (id.isBlank() || id == "null") return null
            val item = UniSyncBridge.parsePasteItem(data)
            val ticket = (data.opt("capture_ticket") as? String)?.takeIf { it.isNotBlank() && it != "null" }
            ShareCaptureDetails(item, ticket)
        }
        return records.takeIf { it.isNotEmpty() }
    }
}

// Missing representations are recoverable. A denied URI grant must end the import.
private inline fun tryOpenStream(open: () -> InputStream?): InputStream? = try {
    open()
} catch (_: FileNotFoundException) {
    null
} catch (_: UnsupportedOperationException) {
    null
}

/** Some Gallery providers advertise a vendor or text MIME for an image. Trust the bytes. */
internal fun singleDesktopImage(attachments: List<LocalAttachment>): LocalAttachment? {
    val attachment = attachments.singleOrNull() ?: return null
    val mime = desktopImageMimeForFile(attachment.file) ?: return null
    return attachment.copy(mimeType = mime)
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
    // A text file beginning with "BM" isn't a bitmap. Check the reserved header fields.
    header.size >= 14 && header[0] == 66.toByte() && header[1] == 77.toByte() &&
        (6..9).all { header[it] == 0.toByte() } -> "image/bmp"
    else -> null
}

private fun concreteMime(mime: String?): String? =
    mime?.substringBefore(';')?.trim()?.lowercase()?.takeIf {
        '/' in it && '*' !in it && it !in listOf(
            "application/octet-stream", "text/uri-list", ClipDescription.MIMETYPE_TEXT_INTENT, "vnd.android.document/directory"
        )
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
