package org.unisync.android.clipboard

import android.content.ActivityNotFoundException
import android.content.ClipData
import android.content.Context
import android.content.Intent
import android.net.Uri
import android.os.Environment
import android.os.PersistableBundle
import android.os.SystemClock
import android.util.LruCache
import android.webkit.MimeTypeMap
import androidx.core.content.FileProvider
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext
import org.unisync.android.nativebridge.PasteItem
import org.unisync.android.nativebridge.UniSyncBridge
import org.unisync.android.service.UniSyncForegroundService
import org.unisync.android.ui.theme.UniSyncPrefs
import java.io.File
import java.nio.file.Files
import java.util.ArrayList
import java.util.Locale
import java.util.UUID

/** [published] is set for a file in shared storage. Read that one through its URI: [file] is only its name. */
internal data class LocalAttachment(val file: File, val mimeType: String, val published: Uri? = null) {
    fun uri(context: Context): Uri =
        published ?: FileProvider.getUriForFile(context, fileProviderAuthority(context), file)

    /** What [saveAttachment] reads. */
    val source: String get() = published?.toString() ?: file.path
}

internal fun fileProviderAuthority(context: Context): String = "${context.packageName}.fileprovider"

internal fun receivedFilesDirectory(context: Context): File =
    UniSyncForegroundService.profileDirectory(context).resolve("received-files")

internal fun receivedAttachment(context: Context, path: String): LocalAttachment {
    if (path.startsWith(CONTENT_PREFIX)) return publishedAttachment(context, Uri.parse(path))
    val file = File(path).canonicalFile
    @Suppress("DEPRECATION")
    val legacy = File(Environment.getExternalStoragePublicDirectory(Environment.DIRECTORY_DOWNLOADS), "UniSync")
    val roots = listOf(receivedFilesDirectory(context), legacy)
    require(file.isFile && roots.any { file.toPath().startsWith(it.canonicalFile.toPath()) })
    return LocalAttachment(file, mimeForName(file.name))
}

internal fun mimeForName(name: String): String {
    val extension = name.substringAfterLast('.', "").lowercase(Locale.ROOT)
    return when (extension) {
        "md", "markdown" -> "text/markdown"
        else -> MimeTypeMap.getSingleton().getMimeTypeFromExtension(extension) ?: "application/octet-stream"
    }
}

internal fun attachmentName(name: String?, fallback: String, mime: String): String {
    val clean = name?.map { if (it in "/\\:\u0000" || it.isISOControl()) '_' else it }?.joinToString("")?.trim()
    val base = clean?.takeUnless { it.isEmpty() || it == "." || it == ".." } ?: fallback
    if (File(base).extension.isNotEmpty() || mime == "application/octet-stream" || '*' in mime) return base
    val extension = MimeTypeMap.getSingleton().getExtensionFromMimeType(mime)
    return if (extension == null) base else "${base.trimEnd('.')}.$extension"
}

/** Bound total pixels and the longest edge independently for very tall scroll captures. */
internal fun previewSampleSize(width: Int, height: Int, budgetEdge: Int, maxDimension: Int): Int {
    val edge = maxOf(width, height).toLong()
    val pixels = width.toLong() * height
    val budget = budgetEdge.toLong() * budgetEdge
    var sample = 1
    while (edge > maxDimension.toLong() * sample || pixels / sample / sample > budget) sample *= 2
    return sample
}

internal object ClipboardFiles {
    internal val lock = Mutex()
    private val materialized = LruCache<String, List<LocalAttachment>>(32)

    /** Remove deleted, expired and out-of-scope materializations, never active
     * transfers, Inbox shares, or attachments still visible to the caller. */
    suspend fun pruneUnavailable(
        context: Context,
        visible: (String) -> Boolean = UniSyncBridge::visibleInWorkspace
    ) = withContext(Dispatchers.IO) {
        lock.withLock {
            val root = File(context.cacheDir, "clipboard-items")
            if (Files.isSymbolicLink(root.toPath())) return@withLock
            root.listFiles()?.forEach { entry ->
                val id = runCatching { UUID.fromString(entry.name) }.getOrNull() ?: return@forEach
                if (entry.name != id.toString() || visible(entry.name)) return@forEach
                // Files.walk does not follow symbolic links.
                runCatching {
                    Files.walk(entry.toPath()).use { paths ->
                        paths.sorted(Comparator.reverseOrder()).forEach { Files.deleteIfExists(it) }
                    }
                }
                materialized.evictAll()
            }
            Unit
        }
    }

    suspend fun get(context: Context, item: PasteItem): List<LocalAttachment> = withContext(Dispatchers.IO) {
        lock.withLock {
            check(UniSyncBridge.visibleInWorkspace(item.id)) { "Attachment unavailable" }
            val engineId = UUID.fromString(item.id)
            val image = item.primaryType.equals("Image", ignoreCase = true)
            val key = "${context.cacheDir}/$engineId/${item.fileName.orEmpty()}"
            materialized.get(key)?.takeIf { files -> files.all { it.file.isFile } }?.let { return@withLock it }

            val root = File(context.cacheDir, "clipboard-items/$engineId").apply { mkdirs() }.canonicalFile
            val mime = item.mimeType?.takeIf { image && it.startsWith("image/") } ?: "image/png"
            val imageName = attachmentName(
                item.fileName?.substringBeforeLast('.')?.let { base ->
                    val extension = MimeTypeMap.getSingleton().getExtensionFromMimeType(mime) ?: "png"
                    "$base.$extension"
                },
                "image",
                mime
            )
            val output = if (image) File(root, imageName) else root
            val result = UniSyncBridge.pullBlob(item.id, output.absolutePath)
            check(result.optBoolean("ok")) { "Attachment unavailable" }
            val data = checkNotNull(result.optJSONObject("data"))
            val paths = data.optJSONArray("paths")?.let { arr ->
                (0 until arr.length()).map { File(arr.getString(it)).canonicalFile }
            } ?: listOf(File(data.getString("path")).canonicalFile)
            check(paths.all { it.toPath().startsWith(root.toPath()) })
            val files = paths.flatMap { path ->
                // Android consumers receive individual documents, including the files in a staged folder.
                path.walkTopDown().filter(File::isFile).map { file ->
                    LocalAttachment(file, if (image) mime else mimeForName(file.name))
                }.toList()
            }
            check(files.isNotEmpty()) { "This selection has no files" }
            check(UniSyncBridge.visibleInWorkspace(item.id)) { "Attachment unavailable" }
            materialized.put(key, files)
            files
        }
    }

    /**
     * Clears cached clipboard files safely under [lock], skipping active transfer staging
     * directories and pending APK update downloads.
     */
    suspend fun clearTemporaryFiles(
        context: Context,
        skipActiveTransfers: Boolean = true,
        skipPendingUpdates: Boolean = true
    ) = withContext(Dispatchers.IO) {
        lock.withLock {
            materialized.evictAll()
            // Let the stage manager sweep under the same lock used to register new sends.
            if (skipActiveTransfers) SendStageManager.refreshTransfers(context)
            context.cacheDir.listFiles()?.forEach { entry ->
                val skip = (entry == SendStageManager.rootDir(context) && skipActiveTransfers) ||
                    (entry.name == "updates" && skipPendingUpdates && entry.hasRecentApk())
                if (!skip) {
                    runCatching { entry.deleteRecursively() }
                }
            }
        }
    }

    private fun File.hasRecentApk(): Boolean {
        if (!isDirectory) return false
        val cutoff = System.currentTimeMillis() - 30 * 60 * 1_000L
        return listFiles()?.any { it.isFile && it.extension.equals("apk", ignoreCase = true) && it.lastModified() >= cutoff } == true
    }
}

// Some OEMs strip custom clip extras. Hold only short-lived hashes in memory so
// an immediate echo of a history item or OTP cannot be imported as a new copy.
internal object RecentClipboardWrites {
    private val writes = LruCache<String, Long>(8)

    private fun digest(text: String) = computePayloadHash(emptyList(), listOf(ClipText(text)))

    fun remember(context: Context, clip: ClipData) {
        val now = SystemClock.elapsedRealtime()
        writes.put("${clip.description.label.hashCode()}:${computeClipHash(clip)}", now)
        if (UniSyncPrefs.shizukuCapture(context)) {
            clip.getItemAt(0).text?.toString()?.let { writes.put(digest(it), now) }
        }
    }

    fun matches(text: String): Boolean = recent(digest(text))

    fun matches(clip: ClipData, payload: CapturePayload): Boolean =
        recent("${clip.description.label.hashCode()}:${payload.contentHash}")

    private fun recent(key: String): Boolean {
        val written = writes.get(key) ?: return false
        return SystemClock.elapsedRealtime() - written in 0L..3_000L
    }
}

internal fun Context.writeOwnedClip(clip: ClipData, sensitive: Boolean = false, request: Long? = null): Boolean =
    LastLocalCopy.writeIfCurrent(request) {
        clip.description.extras = PersistableBundle().apply {
            putBoolean(OWN_CLIP_EXTRA, true)
            if (sensitive) putBoolean(SENSITIVE_EXTRA, true)
        }
        RecentClipboardWrites.remember(this, clip)
        clipboardManager(this).setPrimaryClip(clip)
        LastLocalCopy.note(System.currentTimeMillis())
    }

internal fun Context.writeTextClip(
    label: String, text: String, html: String? = null, sensitive: Boolean = false, request: Long? = null
) = writeOwnedClip(
    if (html == null) ClipData.newPlainText(label, text) else ClipData.newHtmlText(label, text, html),
    sensitive, request
)

/** Writes text taken from [item], hiding it from clipboard previews when the item is sensitive. */
internal fun Context.writeItemClip(item: PasteItem, text: String, html: String? = null, request: Long? = null) =
    writeTextClip("UniSync", text, html, sensitive = item.isOtp, request = request)

private fun List<LocalAttachment>.asClipData(context: Context): ClipData {
    val first = first()
    return ClipData(
        if (size == 1) first.file.name else "$size files",
        map { it.mimeType }.distinct().toTypedArray(),
        ClipData.Item(first.uri(context))
    ).also { clip ->
        drop(1).forEach { clip.addItem(ClipData.Item(it.uri(context))) }
    }
}

internal fun Context.copyAttachments(files: List<LocalAttachment>, request: Long? = null) =
    writeOwnedClip(files.asClipData(this), request = request)


internal val PasteItem.canPasteAsText: Boolean
    get() = primaryType in setOf("Text", "Url", "Html", "Rtf", "Color") && previewText.isNotEmpty()

/**
 * Call only when Android permits inspection of the clipboard in this profile.
 * Handles Samsung One UI devices that report `ClipDescription.timestamp == 0` via
 * content-hash + monotonic observation tracking instead of silently skipping incoming pastes forever.
 */
internal fun Context.applyIncomingClipboard(
    item: PasteItem,
    revision: Long,
    allowEmptyClipboard: Boolean,
    nowMs: Long = System.currentTimeMillis()
) {
    if (!item.canPasteAsText || revision <= 0) return
    val manager = clipboardManager(this)
    val current = manager.primaryClipDescription
    if (current == null) {
        // A deferred item cannot tell whether an unobserved clipboard was cleared or hidden by Android.
        if (!allowEmptyClipboard || manager.hasPrimaryClip()) return
    } else {
        if (current.extras?.getBoolean(SENSITIVE_EXTRA) == true) return
        val previousRemote = current.extras?.takeIf { it.getBoolean(OWN_CLIP_EXTRA) }
            ?.getLong(REMOTE_CLIP_REVISION)?.takeIf { it > 0 }
        when {
            previousRemote != null -> {
                if (previousRemote > revision) return
                if (previousRemote == revision && (current.extras?.getLong(REMOTE_CLIP_LOGICAL) ?: 0) > item.copiedLogical) return
            }
            current.timestamp > 0 -> {
                if (current.timestamp >= revision) return
            }
            else -> {
                // Samsung One UI and some OEMs return timestamp == 0 for local copies.
                // Track first-observed monotonic time per content hash so newer local copies still win
                // while incoming remote pastes are not permanently skipped.
                val existingClip = runCatching { manager.primaryClip }.getOrNull()
                val clipHash = existingClip?.let(::computeClipHash).orEmpty()
                if (clipHash.isEmpty()) {
                    if (!allowEmptyClipboard) return
                } else {
                    val observedMs = ZeroTimestampTracker.firstObservedMs(
                        context = this,
                        contentHash = clipHash,
                        nowMs = nowMs,
                        recordIfMissing = !allowEmptyClipboard
                    )
                    if (observedMs != null) {
                        if (observedMs >= revision) return
                    } else if (!allowEmptyClipboard) {
                        // Brand-new local clip copied while backgrounded on a zero-timestamp device: preserve it.
                        return
                    }
                }
            }
        }
    }
    writeRemoteClip(item, revision)
}

internal suspend fun Context.saveAttachment(path: String, target: Uri): Boolean = withContext(Dispatchers.IO) {
    runCatching {
        val input = if (path.startsWith(CONTENT_PREFIX)) checkNotNull(contentResolver.openInputStream(Uri.parse(path)))
        else File(path).inputStream()
        input.use {
            val output = checkNotNull(contentResolver.openOutputStream(target, "wt"))
            output.use { stream -> input.copyTo(stream, 256 * 1024) }
        }
    }.isSuccess
}

internal fun Context.viewIntent(file: LocalAttachment): Intent = Intent(Intent.ACTION_VIEW).apply {
    setDataAndType(file.uri(this@viewIntent), file.mimeType)
    addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION or Intent.FLAG_ACTIVITY_NEW_TASK)
}

internal fun Context.openAttachment(file: LocalAttachment) {
    val intent = viewIntent(file)
    try {
        startActivity(intent)
    } catch (e: ActivityNotFoundException) {
        if (file.mimeType != "text/markdown") throw e
        startActivity(intent.setDataAndType(intent.data, "text/plain"))
    }
}

internal fun Context.shareAttachments(files: List<LocalAttachment>) = startActivity(shareIntent(files))

internal fun Context.shareIntent(files: List<LocalAttachment>): Intent {
    val attachments = files.asClipData(this)
    val intent = Intent(if (files.size == 1) Intent.ACTION_SEND else Intent.ACTION_SEND_MULTIPLE).apply {
        type = files.map { it.mimeType }.distinct().singleOrNull()
            ?: files.map { it.mimeType.substringBefore('/') }.distinct().singleOrNull()?.let { "$it/*" }
            ?: "*/*"
        clipData = attachments
        addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
        if (files.size == 1) putExtra(Intent.EXTRA_STREAM, attachments.getItemAt(0).uri)
        else putParcelableArrayListExtra(Intent.EXTRA_STREAM, ArrayList(files.map { it.uri(this@shareIntent) }))
    }
    return Intent.createChooser(intent, "Share files").addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
}
