package org.unisync.android.clipboard

import android.content.Context
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.util.AtomicFile
import com.googlecode.tesseract.android.TessBaseAPI
import java.io.File
import java.lang.LinkageError
import java.security.MessageDigest
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext
import org.unisync.android.nativebridge.PasteItem
import org.unisync.android.nativebridge.UniSyncBridge

/** User-initiated OCR. Only the bundled language model lives outside the clip cache. */
internal object ImageText {
    private const val MODEL = "eng.traineddata"
    private const val SHA256 = "7d4322bd2a7749724879683fc3912cb542f19906c83bcc1a52132556427170b2"
    private const val MAX_EDGE = 2048
    private val recognition = Mutex()

    internal fun sampleSize(width: Int, height: Int): Int {
        require(width > 0 && height > 0)
        var sample = 1
        while (maxOf(width, height).toLong() > MAX_EDGE.toLong() * sample) sample *= 2
        return sample
    }

    // Tesseract needs a real tessdata directory. Never use a partially installed model.
    internal fun installModel(context: Context): File {
        val root = File(context.noBackupFilesDir, "image-text")
        val model = File(root, "tessdata/$MODEL")
        val atomic = AtomicFile(model)
        fun verified(): Boolean {
            if (model.length() != 4113088L) return false
            val digest = MessageDigest.getInstance("SHA-256")
            atomic.openRead().use { input ->
                val buffer = ByteArray(65536)
                while (true) {
                    val count = input.read(buffer)
                    if (count < 0) break
                    digest.update(buffer, 0, count)
                }
            }
            return digest.digest().joinToString("") { "%02x".format(it) } == SHA256
        }
        if (!verified()) {
            // Discard only invalid copies of the bundled model. Some file systems
            // refuse the final atomic rename over an existing corrupt file.
            atomic.delete()
            model.parentFile?.mkdirs()
            val out = atomic.startWrite()
            try {
                context.assets.open("ocr/$MODEL").use { it.copyTo(out) }
                atomic.finishWrite(out)
            } catch (error: Exception) {
                atomic.failWrite(out)
                throw error
            }
            check(verified())
        }
        return root
    }

    private fun recognize(directory: File, file: File): String? {
        val options = BitmapFactory.Options().apply { inJustDecodeBounds = true }
        BitmapFactory.decodeFile(file.path, options)
        options.inSampleSize = sampleSize(options.outWidth, options.outHeight)
        options.inPreferredConfig = Bitmap.Config.ARGB_8888
        options.inJustDecodeBounds = false
        val bitmap = checkNotNull(BitmapFactory.decodeFile(file.path, options))
        try {
            val tess = TessBaseAPI()
            try {
                check(tess.init(directory.absolutePath, "eng"))
                tess.setImage(bitmap)
                return tess.getUTF8Text()?.trim()?.takeIf { it.isNotEmpty() }
            } finally {
                tess.recycle()
            }
        } finally {
            bitmap.recycle()
        }
    }

    suspend fun extract(context: Context, item: PasteItem): String? = withContext(Dispatchers.IO) {
        require(item.primaryType.equals("image", ignoreCase = true))
        recognition.withLock {
            val file = ClipboardFiles.get(context, item).single().file
            val directory = installModel(context)
            currentCoroutineContext().ensureActive()
            check(UniSyncBridge.visibleInWorkspace(item.id))
            val text = try {
                recognize(directory, file)
            } catch (_: LinkageError) {
                error("Image recognition is unavailable on this device")
            }
            // A synchronous native pass may outlive the sheet or a Space change.
            currentCoroutineContext().ensureActive()
            check(UniSyncBridge.visibleInWorkspace(item.id))
            if (text != null) {
                check(UniSyncBridge.setOcrText(item.id, text).optBoolean("ok"))
                check(UniSyncBridge.visibleInWorkspace(item.id))
            }
            text
        }
    }
}
