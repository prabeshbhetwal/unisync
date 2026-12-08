package org.unisync.android.clipboard

import android.content.ClipData
import android.content.ClipboardManager
import android.content.ContentProvider
import android.content.ContentValues
import android.content.Context
import android.content.Intent
import android.content.pm.ProviderInfo
import android.database.MatrixCursor
import android.net.Uri
import android.os.ParcelFileDescriptor
import android.os.PersistableBundle
import android.provider.OpenableColumns
import android.webkit.MimeTypeMap
import androidx.core.content.FileProvider
import kotlinx.coroutines.runBlocking
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import org.robolectric.shadows.ShadowContentResolver
import org.unisync.android.nativebridge.PasteItem
import java.io.File

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class ClipboardRoutingTest {
    private val context: Context get() = RuntimeEnvironment.getApplication()
    private val clipboard: ClipboardManager get() = clipboardManager(context)

    @Test
    fun capturesTextHtmlAndWebUriAsTextualRepresentations() {
        val html = capturePayload(ClipData.newHtmlText("Example", "Synthetic text", "<b>Synthetic text</b>"))
        assertEquals(listOf(ClipText("Synthetic text", "<b>Synthetic text</b>")), html.text)

        val url = "https://example.test/synthetic"
        val link = capturePayload(ClipData.newRawUri("Example", Uri.parse(url)))
        assertEquals(listOf(ClipText(url)), link.text)
        assertTrue(link.attachments.isEmpty())
    }

    @Test
    fun contentUriWinsOverFilenameEvenForTextMime() {
        val uri = Uri.parse("content://fixtures/readme")
        val clip = ClipData("README.md", arrayOf("text/markdown"), ClipData.Item("README.md", null, uri))
        val payload = capturePayload(clip)
        assertEquals(listOf(uri), payload.attachments)
        assertTrue(payload.text.isEmpty())
        assertEquals("text/markdown", incomingMime(null, emptyList(), "README.md", payload.advertisedTypes))
    }

    @Test
    fun streamAndClipDataKeepEverySharedUriOnceAndIgnoreCaption() {
        val image = Uri.parse("content://fixtures/image")
        val document = Uri.parse("content://fixtures/document")
        val intent = Intent(Intent.ACTION_SEND_MULTIPLE).apply {
            type = "*/*"
            putExtra(Intent.EXTRA_TEXT, "Synthetic caption")
            putParcelableArrayListExtra(Intent.EXTRA_STREAM, arrayListOf(image, document))
            clipData = ClipData.newRawUri("Image", image)
        }
        val payload = intent.sharePayload()
        assertEquals(listOf(image, document), payload.attachments)
        assertTrue(payload.text.isEmpty())
    }

    @Test
    fun singleShareUsesClipDataImageEvenWhenAnExtraContainsFilename() {
        val uri = Uri.parse("content://fixtures/photo")
        val intent = Intent(Intent.ACTION_SEND).apply {
            type = "image/*"
            putExtra(Intent.EXTRA_TEXT, "photo.png")
            clipData = ClipData.newRawUri("Photo", uri)
        }
        val payload = intent.sharePayload()
        assertEquals(listOf(uri), payload.attachments)
        assertTrue(payload.text.isEmpty())
        shadowOf(MimeTypeMap.getSingleton()).addExtensionMimeTypeMapping("png", "image/png")
        assertEquals("image/png", incomingMime(null, emptyList(), "photo.png", payload.advertisedTypes))
        assertEquals("image/jpeg", desktopImageMime(byteArrayOf(-1, -40, -1, -32)))
        assertNull(desktopImageMime("photo.png".toByteArray()))
    }

    @Test
    fun streamsProviderBytesAndKeepsSameNamedAttachmentsDistinct() {
        val bytes = listOf("# First fixture\n".toByteArray(), "# Second fixture\n".toByteArray())
        val inputs = bytes.mapIndexed { index, value ->
            File(context.cacheDir, "source-$index").apply { writeBytes(value) }
        }
        val provider = object : ContentProvider() {
            override fun onCreate() = true
            override fun getType(uri: Uri) = "text/markdown"
            override fun query(
                uri: Uri, projection: Array<out String>?, selection: String?,
                selectionArgs: Array<out String>?, sortOrder: String?
            ) = MatrixCursor(arrayOf(OpenableColumns.DISPLAY_NAME)).apply { addRow(arrayOf("README.md")) }
            override fun openFile(uri: Uri, mode: String): ParcelFileDescriptor =
                ParcelFileDescriptor.open(inputs[uri.lastPathSegment!!.toInt()], ParcelFileDescriptor.MODE_READ_ONLY)
            override fun insert(uri: Uri, values: ContentValues?): Uri? = null
            override fun update(uri: Uri, values: ContentValues?, selection: String?, selectionArgs: Array<out String>?) = 0
            override fun delete(uri: Uri, selection: String?, selectionArgs: Array<out String>?) = 0
        }
        provider.attachInfo(context, ProviderInfo().apply {
            authority = "fixtures"
            packageName = context.packageName
            applicationInfo = context.applicationInfo
            exported = true
        })
        ShadowContentResolver.registerProviderInternal("fixtures", provider)
        val stage = context.cacheDir.resolve("synthetic-stage").apply { mkdirs() }
        val attachments = inputs.indices.map { index ->
            ClipboardCapture.stageAttachment(context, Uri.parse("content://fixtures/$index"), emptyList(), stage)
        }
        assertEquals(listOf("README.md", "README (2).md"), attachments.map { it.file.name })
        attachments.forEachIndexed { index, attachment ->
            assertEquals("text/markdown", attachment.mimeType)
            assertArrayEquals(bytes[index], attachment.file.readBytes())
        }
    }

    @Test
    fun ownTextAndSensitiveWritesAreSkippedButUserCanCopySameTextAgain() {
        context.writeTextClip("UniSync", "Synthetic repeat")
        assertEquals(CaptureResult.SKIPPED, ClipboardCapture.read(context).second)

        clipboard.setPrimaryClip(ClipData.newPlainText("Other app", "Synthetic repeat"))
        assertEquals("Synthetic repeat", ClipboardCapture.read(context).first?.text?.single()?.text)

        clipboard.setPrimaryClip(ClipData.newPlainText("Other app", "Sensitive fixture").apply {
            description.extras = PersistableBundle().apply { putBoolean("android.content.extra.IS_SENSITIVE", true) }
        })
        assertEquals(CaptureResult.SKIPPED, ClipboardCapture.read(context).second)
    }

    @Test
    fun incomingFilesAndImagesLeaveUserClipboardIntact() {
        clipboard.setPrimaryClip(ClipData.newPlainText("Other app", "Keep this"))
        context.applyIncomingClipboard(item("File", "README.md"))
        context.applyIncomingClipboard(item("Image", "photo.png"))
        assertEquals("Keep this", clipboard.primaryClip?.getItemAt(0)?.text)

        context.applyIncomingClipboard(item("Url", "https://example.test/remote"))
        val clip = requireNotNull(clipboard.primaryClip)
        assertEquals("https://example.test/remote", clip.getItemAt(0).text)
        assertTrue(clip.description.shouldSkipCapture())
    }

    @Test
    fun receivedMarkdownUsesNativeFileActions() = runBlocking {
        val bytes = "# Synthetic test document\n".toByteArray()
        val file = receivedFilesDirectory(context).apply { mkdirs() }.resolve("README.md").apply { writeBytes(bytes) }
        val attachment = receivedAttachment(context, file.path)
        context.copyAttachments(listOf(attachment))

        val clip = requireNotNull(clipboard.primaryClip)
        assertEquals("text/markdown", clip.description.getMimeType(0))
        assertTrue(clip.description.shouldSkipCapture())
        val item = clip.getItemAt(0)
        assertNull(item.text)
        assertEquals("content", item.uri.scheme)
        assertArrayEquals(bytes, context.contentResolver.openInputStream(item.uri)?.use { it.readBytes() })

        context.shareAttachments(listOf(attachment))
        val chooser = shadowOf(RuntimeEnvironment.getApplication()).nextStartedActivity
        val share = requireNotNull(chooser.getParcelableExtra(Intent.EXTRA_INTENT, Intent::class.java))
        assertEquals(Intent.ACTION_SEND, share.action)
        assertEquals(item.uri, share.getParcelableExtra(Intent.EXTRA_STREAM, Uri::class.java))
        assertTrue(share.flags and Intent.FLAG_GRANT_READ_URI_PERMISSION != 0)
        assertFalse(share.hasExtra(Intent.EXTRA_TEXT))

        context.openAttachment(attachment)
        val view = shadowOf(RuntimeEnvironment.getApplication()).nextStartedActivity
        assertEquals(Intent.ACTION_VIEW, view.action)
        assertEquals(attachment.uri(context), view.data)
        assertTrue(view.flags and Intent.FLAG_GRANT_READ_URI_PERMISSION != 0)

        val target = File(file.parentFile, "saved.md").apply { writeBytes(ByteArray(64)) }
        val uri = FileProvider.getUriForFile(context, fileProviderAuthority(context), target)
        assertTrue(context.saveAttachment(file.path, uri))
        assertArrayEquals(bytes, target.readBytes())
    }

    private fun item(type: String, preview: String) = PasteItem(
        id = "00000000-0000-4000-8000-000000000001",
        originDeviceId = "fixture",
        originDeviceName = "Synthetic desktop",
        updatedMs = 1,
        primaryType = type,
        previewText = preview,
        sourceAppName = null,
        isCodeSnippet = false,
        codeLanguage = null,
        isPinned = false,
        tags = emptyList(),
        totalSizeBytes = 0,
        fileName = preview.takeUnless { type == "Url" },
        blobCached = false
    )
}
