package org.unisync.android.clipboard

import android.content.ClipData
import android.content.ClipDescription
import android.content.ClipboardManager
import android.content.Context
import android.content.Intent
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.net.Uri
import android.os.Build
import android.provider.OpenableColumns
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext
import org.json.JSONObject
import org.unisync.android.nativebridge.UniSyncBridge
import org.unisync.android.service.UniSyncForegroundService
import java.io.File
import java.io.FileNotFoundException
import java.nio.file.Files

internal data class ClipText(val text: String, val html: String? = null)

internal data class CapturePayload(
    val attachments: List<Uri>,
    val text: List<ClipText>,
    val advertisedTypes: List<String>,
    val timestamp: Long = 0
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
    return CapturePayload(
        attachments,
        if (attachments.isEmpty()) (texts + links).filter { it.text.isNotBlank() }
            .groupBy { it.text }.values.map { variants -> variants.firstOrNull { it.html != null } ?: variants.first() }
        else emptyList(),
        (clip?.description?.types().orEmpty() + listOfNotNull(declaredType)).distinct(),
        timestamp
    )
}

private fun Uri.isWebLink(): Boolean =
    scheme.equals("https", true) || scheme.equals("http", true) || scheme.equals("ftp", true)

internal fun Intent.sharePayload(): CapturePayload {
    val streams = when (action) {
        Intent.ACTION_SEND -> listOfNotNull(
            if (Build.VERSION.SDK_INT >= 33) getParcelableExtra(Intent.EXTRA_STREAM, Uri::class.java)
            else {
                @Suppress("DEPRECATION")
                getParcelableExtra<Uri>(Intent.EXTRA_STREAM)
            }
        )
        Intent.ACTION_SEND_MULTIPLE ->
            if (Build.VERSION.SDK_INT >= 33) getParcelableArrayListExtra(Intent.EXTRA_STREAM, Uri::class.java).orEmpty()
            else {
                @Suppress("DEPRECATION")
                getParcelableArrayListExtra<Uri>(Intent.EXTRA_STREAM).orEmpty()
            }
        else -> emptyList()
    }
    val text = getCharSequenceExtra(Intent.EXTRA_TEXT)?.toString()?.let {
        ClipText(it, getStringExtra(Intent.EXTRA_HTML_TEXT))
    }
    return capturePayload(clipData, streams, text, type)
}

internal object ClipboardCapture {
    private val captureLock = Mutex()
    @Volatile private var capturedTimestamp = 0L

    /** Read on the focus/IME callback. Provider and engine I/O happen off the main thread. */
    fun read(context: Context): Pair<CapturePayload?, CaptureResult> {
        return runCatching {
            val manager = clipboardManager(context)
            val description = manager.primaryClipDescription ?: return null to CaptureResult.EMPTY
            if (description.shouldSkipCapture()) return null to CaptureResult.SKIPPED
            if (description.timestamp > 0 && description.timestamp == capturedTimestamp) {
                return null to CaptureResult.ALREADY_CAPTURED
            }
            val clip = manager.primaryClip ?: return null to CaptureResult.EMPTY
            if (clip.description.shouldSkipCapture()) return null to CaptureResult.SKIPPED
            capturePayload(clip, timestamp = clip.description.timestamp) to CaptureResult.EMPTY
        }.getOrDefault(null to CaptureResult.EMPTY)
    }

    suspend fun capture(context: Context, payload: CapturePayload, source: String): CaptureResult =
        withContext(Dispatchers.IO) {
            captureLock.withLock {
                if (payload.timestamp > 0 && payload.timestamp == capturedTimestamp) {
                    return@withLock CaptureResult.ALREADY_CAPTURED
                }
                if (payload.attachments.isEmpty() && payload.text.isEmpty()) return@withLock CaptureResult.EMPTY
                if (!UniSyncForegroundService.awaitEngine()) return@withLock CaptureResult.UNAVAILABLE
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
                    capturedTimestamp = payload.timestamp.takeIf { it > 0 } ?: capturedTimestamp
                }
                result
            }
        }

    private fun captureAttachments(context: Context, payload: CapturePayload, source: String): CaptureResult {
        // The engine keeps files above its cache threshold as local references. Stage them in filesDir.
        val root = File(context.filesDir, "clipboard-imports").apply { mkdirs() }
        val stage = Files.createTempDirectory(root.toPath(), "capture-").toFile()
        val retained = mutableSetOf<String>()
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
                val image = desktopImageBytes(attachment, stage)
                if (image != null) {
                    return engineResult(listOf(UniSyncBridge.captureImage(image.first, image.second, source)))
                }
            }
            val response = UniSyncBridge.captureFiles(staged.map { it.file.absolutePath }, source)
            val paths = response.optJSONObject("data")?.optJSONArray("retained_paths")
            if (paths != null) {
                for (i in 0 until paths.length()) retained += paths.getString(i)
            }
            return engineResult(listOf(response))
        } finally {
            stage.listFiles()?.filterNot { it.absolutePath in retained }?.forEach { it.delete() }
            if (retained.isEmpty()) stage.delete()
        }
    }

    internal fun stageAttachment(context: Context, uri: Uri, advertised: List<String>, stage: File): LocalAttachment {
        val resolver = context.contentResolver
        // Only Android-granted content URIs are accepted from other apps.
        require(uri.scheme == "content" && uri.authority?.substringAfter('@') != fileProviderAuthority(context))
        val name = runCatching { resolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME), null, null, null)
            ?.use { if (it.moveToFirst()) it.getString(0) else null } }.getOrNull()
        val providerType = runCatching { resolver.getType(uri) }.getOrNull()
        val streamTypes = runCatching { resolver.getStreamTypes(uri, "*/*").orEmpty().toList() }.getOrDefault(emptyList())
        val input = try {
            resolver.openInputStream(uri)
        } catch (_: FileNotFoundException) {
            null
        }
        val mime = incomingMime(providerType.takeIf { input != null }, streamTypes, name, advertised)
        val fileName = attachmentName(name, "attachment", mime)
        var file = File(stage, fileName)
        var suffix = 2
        while (file.exists()) {
            val extension = File(fileName).extension
            val base = if (extension.isEmpty()) fileName else fileName.removeSuffix(".$extension")
            file = File(stage, "$base (${suffix++})" + extension.takeIf { it.isNotEmpty() }?.let { ".$it" }.orEmpty())
        }
        val stream = input ?: resolver.openTypedAssetFileDescriptor(uri, mime, null)?.createInputStream()
            ?: throw FileNotFoundException()
        stream.use { bytes -> file.outputStream().use { bytes.copyTo(it, bufferSize = 256 * 1024) } }
        return LocalAttachment(file, mime)
    }

    private fun desktopImageBytes(attachment: LocalAttachment, stage: File): Pair<ByteArray, String>? {
        val file = attachment.file
        if (file.length() !in 1..MAX_IMAGE_BYTES) return null
        val header = ByteArray(16)
        val count = file.inputStream().use { it.read(header) }
        desktopImageMime(header.copyOf(count.coerceAtLeast(0)))?.let { return file.readBytes() to it }
        if (!attachment.mimeType.startsWith("image/")) return null
        // macOS and Windows accept PNG/JPEG/TIFF/BMP. Convert Android-only decodable formats at a bounded size.
        val bounds = BitmapFactory.Options().apply { inJustDecodeBounds = true }
        BitmapFactory.decodeFile(file.path, bounds)
        if (bounds.outWidth <= 0 || bounds.outHeight <= 0 || bounds.outWidth.toLong() * bounds.outHeight > 12_000_000) {
            return null
        }
        val bitmap = BitmapFactory.decodeFile(file.path) ?: return null
        val png = File.createTempFile("normalised-", ".png", stage)
        try {
            val compressed = png.outputStream().use { bitmap.compress(Bitmap.CompressFormat.PNG, 100, it) }
            return if (compressed && png.length() in 1..MAX_IMAGE_BYTES) png.readBytes() to "image/png" else null
        } finally {
            bitmap.recycle()
            png.delete()
        }
    }

    private fun engineResult(results: List<JSONObject>): CaptureResult = when {
        results.any { !it.optBoolean("ok") } -> CaptureResult.FAILED
        results.all { it.optJSONObject("data")?.optBoolean("suppressed") == true } -> CaptureResult.SKIPPED
        else -> CaptureResult.CAPTURED
    }
}

internal fun desktopImageMime(header: ByteArray): String? = when {
    header.size >= 8 && header.copyOf(8).contentEquals(byteArrayOf(-119, 80, 78, 71, 13, 10, 26, 10)) -> "image/png"
    header.size >= 3 && header[0] == (-1).toByte() && header[1] == (-40).toByte() && header[2] == (-1).toByte() -> "image/jpeg"
    header.size >= 4 && (header.copyOf(4).contentEquals(byteArrayOf(73, 73, 42, 0)) ||
        header.copyOf(4).contentEquals(byteArrayOf(77, 77, 0, 42))) -> "image/tiff"
    header.size >= 2 && header[0] == 66.toByte() && header[1] == 77.toByte() -> "image/bmp"
    else -> null
}

internal fun incomingMime(provider: String?, streams: List<String>, name: String?, advertised: List<String>): String {
    fun String?.specific(): String? =
        this?.substringBefore(';')?.trim()?.lowercase()?.takeIf {
            '/' in it && '*' !in it && it !in listOf("application/octet-stream", "text/uri-list", "vnd.android.document/directory")
        }

    val namedType = mimeForName(name.orEmpty()).specific()
    return provider.specific()
        ?: streams.firstNotNullOfOrNull { it.specific() }
        ?: namedType
        ?: advertised.mapNotNull { it.specific() }.distinct().singleOrNull()
        ?: "application/octet-stream"
}
