package org.unisync.android.ui.state

import android.content.Context
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.util.Base64
import android.util.LruCache
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.asImageBitmap
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import org.unisync.android.clipboard.ClipboardFiles
import org.unisync.android.nativebridge.PasteItem
import java.io.File

/**
 * Bounded in-memory bitmap cache for decoded clip thumbnails and sampled detail images.
 * All decoding runs off the main thread on [Dispatchers.Default] / [Dispatchers.IO].
 */
internal object ImageThumbnailCache {
    private const val MAX_CACHE_BYTES = 8 * 1024 * 1024 // 8 MiB bounded cache

    private val cache = object : LruCache<String, Bitmap>(MAX_CACHE_BYTES) {
        override fun sizeOf(key: String, value: Bitmap): Int =
            value.allocationByteCount.coerceAtLeast(1)
    }

    fun getCached(key: String): Bitmap? = cache.get(key)

    fun clear() {
        cache.evictAll()
    }

    suspend fun decodeThumbnail(itemId: String, thumbnailB64: String?): Bitmap? {
        if (thumbnailB64.isNullOrBlank()) return null
        val key = "thumb:$itemId:${thumbnailB64.hashCode()}"
        cache.get(key)?.takeIf { !it.isRecycled }?.let { return it }
        return withContext(Dispatchers.Default) {
            val decoded = runCatching {
                val bytes = Base64.decode(thumbnailB64, Base64.DEFAULT)
                val opts = BitmapFactory.Options().apply {
                    inPreferredConfig = Bitmap.Config.ARGB_8888
                }
                BitmapFactory.decodeByteArray(bytes, 0, bytes.size, opts)
            }.getOrNull()
            if (decoded != null) {
                cache.put(key, decoded)
            }
            decoded
        }
    }

    suspend fun decodeSampledFile(file: File, maxEdgePx: Int = 1440): Bitmap? {
        if (!file.isFile) return null
        val key = "file:${file.absolutePath}:${file.lastModified()}:$maxEdgePx"
        cache.get(key)?.takeIf { !it.isRecycled }?.let { return it }
        return withContext(Dispatchers.IO) {
            val decoded = runCatching {
                val bounds = BitmapFactory.Options().apply { inJustDecodeBounds = true }
                BitmapFactory.decodeFile(file.absolutePath, bounds)
                if (bounds.outWidth <= 0 || bounds.outHeight <= 0) return@runCatching null
                var sample = 1
                while (bounds.outWidth / sample > maxEdgePx || bounds.outHeight / sample > maxEdgePx) {
                    sample *= 2
                }
                val opts = BitmapFactory.Options().apply {
                    inSampleSize = sample
                    inPreferredConfig = Bitmap.Config.ARGB_8888
                }
                BitmapFactory.decodeFile(file.absolutePath, opts)
            }.getOrNull()
            if (decoded != null) {
                cache.put(key, decoded)
            }
            decoded
        }
    }
}

@Composable
internal fun rememberThumbnailBitmap(itemId: String, thumbnailB64: String?): ImageBitmap? {
    val cached = remember(itemId, thumbnailB64) {
        if (thumbnailB64.isNullOrBlank()) null
        else ImageThumbnailCache.getCached("thumb:$itemId:${thumbnailB64.hashCode()}")?.asImageBitmap()
    }
    var bitmap by remember(itemId, thumbnailB64) { mutableStateOf(cached) }
    LaunchedEffect(itemId, thumbnailB64) {
        if (bitmap == null && !thumbnailB64.isNullOrBlank()) {
            bitmap = ImageThumbnailCache.decodeThumbnail(itemId, thumbnailB64)?.asImageBitmap()
        }
    }
    return bitmap
}

@Composable
internal fun rememberFullImageBitmap(context: Context, item: PasteItem): ImageBitmap? {
    val thumb = rememberThumbnailBitmap(item.id, item.thumbnailB64)
    var full by remember(item.id, item.blobCached) { mutableStateOf<ImageBitmap?>(null) }
    LaunchedEffect(item.id, item.blobCached) {
        if (item.blobCached) {
            val decoded = runCatching {
                val files = ClipboardFiles.get(context, item)
                files.firstOrNull()?.file?.let { ImageThumbnailCache.decodeSampledFile(it) }
            }.getOrNull()
            if (decoded != null) full = decoded.asImageBitmap()
        }
    }
    return full ?: thumb
}
