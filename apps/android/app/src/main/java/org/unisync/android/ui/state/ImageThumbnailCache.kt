package org.unisync.android.ui.state

import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.util.Base64
import android.util.LruCache
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.platform.LocalContext
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.withContext
import org.json.JSONObject
import org.unisync.android.clipboard.ClipboardFiles
import org.unisync.android.clipboard.MAX_IMAGE_BYTES
import org.unisync.android.clipboard.MAX_SCREENSHOT_BYTES
import org.unisync.android.clipboard.mimeForName
import org.unisync.android.clipboard.previewSampleSize
import org.unisync.android.nativebridge.PasteItem
import org.unisync.android.nativebridge.UniSyncBridge
import java.io.File
import java.lang.OutOfMemoryError
import kotlin.collections.IndexedValue

/**
 * Bounded in-memory bitmap cache for decoded clip thumbnails and sampled detail images.
 * All decoding runs off the main thread on [Dispatchers.Default] / [Dispatchers.IO].
 */
internal object ImageThumbnailCache {
    private const val MAX_CACHE_BYTES = 8 * 1024 * 1024 // 8 MiB bounded cache
    private const val MAX_INLINE_BASE64_LENGTH = 90 * 1024 // A 64 KiB wire thumbnail plus base64 overhead.
    private const val THUMBNAIL_EDGE_PX = 512
    val previewIo = Dispatchers.IO.limitedParallelism(2)

    private val cache = object : LruCache<String, Bitmap>(MAX_CACHE_BYTES) {
        override fun sizeOf(key: String, value: Bitmap): Int =
            value.allocationByteCount.coerceAtLeast(1)
    }

    fun clear() {
        cache.evictAll()
    }

    suspend fun decodeThumbnail(itemId: String, thumbnailB64: String?, detail: Boolean = false): Bitmap? {
        if (thumbnailB64.isNullOrBlank() || thumbnailB64.length > MAX_INLINE_BASE64_LENGTH) return null
        val edge = if (detail) 1440 else THUMBNAIL_EDGE_PX
        val key = "thumb:$itemId:$edge:${thumbnailB64.hashCode()}"
        cache.get(key)?.takeIf { !it.isRecycled }?.let { return it }
        return withContext(Dispatchers.Default) {
            val decoded = runCatching {
                val bytes = Base64.decode(thumbnailB64, Base64.DEFAULT)
                decodeSampled(edge) { options ->
                    BitmapFactory.decodeByteArray(bytes, 0, bytes.size, options)
                }
            }.getOrNull()
            if (decoded != null) {
                cache.put(key, decoded)
            }
            decoded
        }
    }

    suspend fun loadOriginal(
        item: PasteItem,
        detail: Boolean,
        readComponent: (String, Int?, Long) -> ByteArray? = UniSyncBridge::readCachedImageComponent
    ): Bitmap? {
        if (!item.canLoadImageOriginal) return null
        val edge = if (detail) 1440 else THUMBNAIL_EDGE_PX
        // Bound retries for a cover image. The detail view can open each file individually.
        val indexes = if (item.primaryType == "File" && item.imageFiles.isNotEmpty()) {
            item.imageFiles.take(3).map { it.index }
        } else listOf(null)
        return withContext(previewIo) {
            for (index in indexes) {
                ensureActive()
                val key = "original:${item.id}:$index:$edge"
                cache.get(key)?.takeIf { !it.isRecycled }?.let { return@withContext it }
                val bytes = try {
                    readComponent(item.id, index, MAX_IMAGE_BYTES)
                } catch (cancelled: CancellationException) {
                    throw cancelled
                } catch (_: Exception) {
                    null
                } catch (_: UnsatisfiedLinkError) {
                    return@withContext null
                } ?: continue
                if (bytes.size.toLong() !in 1..MAX_IMAGE_BYTES) continue
                val bitmap = runCatching {
                    decodeSampled(edge) { BitmapFactory.decodeByteArray(bytes, 0, bytes.size, it) }
                }.getOrNull() ?: continue
                cache.put(key, bitmap)
                return@withContext bitmap
            }
            null
        }
    }

    /** Sample a cached long screenshot from disk for zoom. Its tiny wire thumbnail
     * is a placeholder and the encoded original is too large for a JNI array. */
    suspend fun loadLargeDetail(item: PasteItem, localFile: suspend () -> File?): Bitmap? {
        if (!item.canSampleLargeImage) return null
        val key = "large:${item.id}"
        cache.get(key)?.takeIf { !it.isRecycled }?.let { return it }
        return withContext(previewIo) {
            try {
                val file = localFile() ?: return@withContext null
                if (file.length() != item.totalSizeBytes) return@withContext null
                ensureActive()
                decodeSampled(1440) { BitmapFactory.decodeFile(file.path, it) }?.also { cache.put(key, it) }
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (_: Exception) {
                null
            } catch (_: OutOfMemoryError) {
                null
            } catch (_: UnsatisfiedLinkError) {
                null
            }
        }
    }

    private inline fun decodeSampled(maxEdgePx: Int, decode: (BitmapFactory.Options) -> Bitmap?): Bitmap? {
        val options = BitmapFactory.Options().apply { inJustDecodeBounds = true }
        decode(options)
        if (options.outWidth <= 0 || options.outHeight <= 0) return null
        val maxDimension = if (maxEdgePx > THUMBNAIL_EDGE_PX) 4096 else maxEdgePx
        options.inJustDecodeBounds = false
        options.inSampleSize = previewSampleSize(options.outWidth, options.outHeight, maxEdgePx, maxDimension)
        options.inPreferredConfig = Bitmap.Config.ARGB_8888
        return decode(options)
    }
}

private val PasteItem.hasImageOriginal: Boolean
    get() = when (primaryType) {
        "Image" -> true
        "File" -> imageFiles.isNotEmpty() || mimeType?.startsWith("image/") == true ||
            fileName?.let { mimeForName(it).startsWith("image/") } == true
        else -> false
    }

internal val PasteItem.hasImagePreview: Boolean
    get() = hasImageOriginal || (primaryType == "File" && !thumbnailB64.isNullOrBlank())

internal val PasteItem.canSampleLargeImage: Boolean
    get() = blobCached && primaryType == "Image" && totalSizeBytes in (MAX_IMAGE_BYTES + 1)..MAX_SCREENSHOT_BYTES

internal val PasteItem.canLoadImageOriginal: Boolean
    get() = blobCached && hasImageOriginal && (
        (primaryType == "File" && imageFiles.isNotEmpty()) || totalSizeBytes in 1..MAX_IMAGE_BYTES
    )

internal data class ClipImagePreview(val bitmap: ImageBitmap? = null, val loading: Boolean = false)

internal data class ImageFilePage(
    val files: List<IndexedValue<String>>,
    val total: Int = files.size,
    val offset: Int = 0,
    val failed: Boolean = false
)

@Composable
internal fun rememberImageFiles(item: PasteItem, position: Int = 0, retry: Int = 0): ImageFilePage {
    if (!item.manifestSpilled || !item.blobCached) return ImageFilePage(item.imageFiles)
    val offset = position / 12 * 12
    val page = remember(item.id) { mutableStateOf(ImageFilePage(emptyList())) }
    LaunchedEffect(page, offset, retry) {
        val result = withContext(ImageThumbnailCache.previewIo) {
            try {
                val result = UniSyncBridge.workspace("workspace.imageFiles", JSONObject()
                    .put("item_id", item.id).put("offset", offset))
                val entries = result.getJSONArray("entries")
                val files = List(entries.length()) {
                    val entry = entries.getJSONObject(it)
                    IndexedValue(entry.getInt("index"), entry.getString("relative_path"))
                }
                ImageFilePage(files, result.getInt("total"), offset)
            } catch (e: CancellationException) {
                throw e
            } catch (_: Exception) {
                null
            }
        }
        page.value = result ?: page.value.copy(failed = true)
    }
    return page.value
}

@Composable
internal fun rememberClipImagePreview(
    item: PasteItem,
    detail: Boolean = false,
    retry: Int = 0,
    readComponent: (String, Int?, Long) -> ByteArray? = UniSyncBridge::readCachedImageComponent
): ClipImagePreview {
    val context = LocalContext.current.applicationContext
    val largeDetail = detail && item.canSampleLargeImage
    val canLoadOriginal = item.canLoadImageOriginal || largeDetail
    val inline = item.thumbnailB64?.takeIf { item.hasImagePreview }
    val preview = remember(item.id, inline, canLoadOriginal, item.imageFiles, detail, largeDetail, retry) {
        mutableStateOf(ClipImagePreview(loading = canLoadOriginal || !inline.isNullOrBlank()))
    }
    LaunchedEffect(preview) {
        val thumb = ImageThumbnailCache.decodeThumbnail(item.id, inline, detail)?.asImageBitmap()
        val loadOriginal = canLoadOriginal && (detail || thumb == null)
        preview.value = ClipImagePreview(thumb, loading = loadOriginal)
        if (loadOriginal) {
            val original = if (largeDetail) {
                ImageThumbnailCache.loadLargeDetail(item) { ClipboardFiles.get(context, item).singleOrNull()?.file }
            } else ImageThumbnailCache.loadOriginal(item, detail, readComponent)
            preview.value = ClipImagePreview(original?.asImageBitmap() ?: thumb)
        }
    }
    return preview.value
}
