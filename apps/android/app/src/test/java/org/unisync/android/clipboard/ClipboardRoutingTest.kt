package org.unisync.android.clipboard

import android.content.ClipData
import android.content.ClipboardManager
import android.content.ContentProvider
import android.content.ContentValues
import android.content.Context
import android.content.Intent
import android.content.pm.ProviderInfo
import android.content.res.AssetFileDescriptor
import android.database.MatrixCursor
import android.net.Uri
import android.os.Bundle
import android.os.ParcelFileDescriptor
import android.os.PersistableBundle
import android.provider.OpenableColumns
import android.webkit.MimeTypeMap
import androidx.core.content.FileProvider
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.runBlocking
import org.json.JSONObject
import org.junit.After
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertThrows
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import org.robolectric.annotation.Implementation
import org.robolectric.annotation.Implements
import org.robolectric.shadow.api.Shadow
import org.robolectric.shadows.ShadowContentResolver
import org.robolectric.util.ReflectionHelpers
import org.unisync.android.nativebridge.ClipboardDownloadMode
import org.unisync.android.nativebridge.PasteItem
import org.unisync.android.nativebridge.parseClipboardDownloadPolicyState
import org.unisync.android.service.UniSyncForegroundService
import org.unisync.android.ui.theme.UniSyncPrefs
import java.io.File
import java.io.FileNotFoundException
import java.io.RandomAccessFile
import java.util.Base64

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class ClipboardRoutingTest {
    private val context: Context get() = RuntimeEnvironment.getApplication()
    private val clipboard: ClipboardManager get() = clipboardManager(context)

    @After
    fun clearCaptureCache() = ClipboardCapture.resetCacheForTesting()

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
    fun shareUsesIntentDataAndHonoursSensitivity() {
        val uri = Uri.parse("content://fixtures/attachment")
        val intent = Intent(Intent.ACTION_SEND).apply {
            setDataAndType(uri, "text/markdown")
            putExtra(SENSITIVE_EXTRA, true)
            putExtra(Intent.EXTRA_TEXT, "filename.md")
        }
        val payload = intent.sharePayload()
        assertEquals(listOf(uri), payload.attachments)
        assertTrue(payload.text.isEmpty())
        assertTrue(payload.sensitive)
    }

    @Test
    fun imageIntentDataUsesTheSameUriAndHashAsDirectCopyWithoutFollowingTextOrArbitraryIntents() {
        val uri = Uri.parse("content://fixtures/photo")
        val image = Intent(Intent.ACTION_VIEW).setDataAndType(uri, "image/jpeg")
        val clip = ClipData.newIntent("Gallery", image)
        val payload = capturePayload(clip)
        assertEquals(listOf(uri), payload.attachments)
        assertTrue("image/jpeg" in payload.advertisedTypes)
        assertEquals(capturePayload(ClipData.newRawUri("Gallery", uri)).contentHash, payload.contentHash)
        assertTrue(capturePayload(ClipData.newPlainText("Text", uri.toString())).attachments.isEmpty())
        assertTrue(capturePayload(ClipData.newIntent("Other", Intent(Intent.ACTION_VIEW, uri))).attachments.isEmpty())
        image.putExtra(SENSITIVE_EXTRA, true)
        clipboard.setPrimaryClip(clip)
        assertEquals(CaptureResult.SKIPPED, ClipboardCapture.read(context).second)
        assertTrue(Intent(Intent.ACTION_SEND).apply { clipData = clip }.sharePayload().sensitive)
    }

    @Test
    fun disablingAutoSyncWhileReadingTheImageDiscardsTheStageAndLeavesTheRevisionAvailable() = runBlocking {
        val file = File(context.cacheDir, "photo").apply { writeBytes(byteArrayOf(-1, -40, -1, -32)) }
        registerProvider(object : FixtureProvider() {
            override fun getType(uri: Uri) = "image/jpeg"
            override fun openFile(uri: Uri, mode: String): ParcelFileDescriptor {
                UniSyncPrefs.setAutomaticClipboardSync(context!!, false)
                return ParcelFileDescriptor.open(file, ParcelFileDescriptor.MODE_READ_ONLY)
            }
        })
        clipboard.setPrimaryClip(ClipData.newRawUri("Gallery", Uri.parse("content://fixtures/slow")))
        val payload = requireNotNull(ClipboardCapture.read(context).first)
        val state = ReflectionHelpers.getStaticField<MutableStateFlow<UniSyncForegroundService.EngineState>>(
            UniSyncForegroundService::class.java, "mutableEngineState"
        )
        state.value = UniSyncForegroundService.EngineState.READY
        try {
            val result = ClipboardCapture.capture(context, payload, "Fixture") {
                UniSyncPrefs.automaticClipboardSync(context)
            }
            assertEquals(CaptureResult.PAUSED, result)
            assertTrue(context.filesDir.resolve("clipboard-imports").listFiles().orEmpty().isEmpty())
            assertEquals(payload, ClipboardCapture.read(context).first)
        } finally {
            UniSyncForegroundService.resetLifecycleForTesting()
        }
    }

    @Test
    fun galleryCopyFallsBackFromMissingTypedStreamAndRoutesBySignatureDespiteVendorMime() {
        // Synthetic input at the reported size. Routing only reads the signature.
        val bytes = byteArrayOf(-1, -40, -1, -32).copyOf(457 * 1024)
        val source = File(context.cacheDir, "vendor-image").apply { writeBytes(bytes) }
        val seen = mutableListOf<String>()
        registerProvider(object : FixtureProvider() {
            override fun getType(uri: Uri) = "application/vnd.fixture.gallery"
            override fun getStreamTypes(uri: Uri, mimeTypeFilter: String) = arrayOf("image/jpeg")
            override fun openFile(uri: Uri, mode: String): ParcelFileDescriptor =
                ParcelFileDescriptor.open(source, ParcelFileDescriptor.MODE_READ_ONLY)

            override fun openTypedAssetFile(uri: Uri, mimeTypeFilter: String, opts: Bundle?): AssetFileDescriptor {
                seen += mimeTypeFilter
                if (mimeTypeFilter != "*/*") throw FileNotFoundException()
                return AssetFileDescriptor(openFile(uri, "r"), 0, source.length())
            }
        })
        val uri = Uri.parse("content://fixtures/photo")
        clipboard.setPrimaryClip(ClipData("Gallery", arrayOf("image/jpeg"), ClipData.Item("photo.jpg", null, uri)))
        val payload = requireNotNull(ClipboardCapture.read(context).first)
        assertTrue(payload.text.isEmpty())
        val staged = ClipboardCapture.stageAttachment(
            context, payload.attachments.single(), payload.advertisedTypes, context.cacheDir
        )
        assertEquals("image/jpeg", seen.first())
        assertEquals("application/vnd.fixture.gallery", staged.mimeType)
        val routed = requireNotNull(singleDesktopImage(listOf(staged)))
        assertEquals("image/jpeg", routed.mimeType)
        assertArrayEquals(bytes, routed.file.readBytes())
        assertNull(singleDesktopImage(listOf(staged, staged)))
        ClipboardCapture.recordCaptured(context, payload.timestamp, payload.contentHash)
        assertEquals(CaptureResult.ALREADY_CAPTURED, ClipboardCapture.read(context).second)
    }

    @Test
    fun explicitJpegShareCanReuseAnEarlierContentUriBackedByHeic() = runBlocking {
        val uri = Uri.parse("content://fixtures/current-photo")
        val payload = Intent(Intent.ACTION_SEND).apply {
            type = "image/jpeg"
            putExtra(Intent.EXTRA_STREAM, uri)
        }.sharePayload()
        val jpeg = File(context.cacheDir, "converted.jpg").apply { writeBytes(byteArrayOf(-1, -40, -1, -32)) }
        var requested: String? = null
        registerProvider(object : FixtureProvider() {
            override fun getType(uri: Uri) = "image/heic"
            override fun getStreamTypes(uri: Uri, mimeTypeFilter: String) = arrayOf("image/jpeg")
            override fun openTypedAssetFile(uri: Uri, mimeTypeFilter: String, opts: Bundle?): AssetFileDescriptor {
                requested = mimeTypeFilter
                return AssetFileDescriptor(ParcelFileDescriptor.open(jpeg, ParcelFileDescriptor.MODE_READ_ONLY), 0, jpeg.length())
            }
        })
        ClipboardCapture.recordCaptured(context, 0L, payload.contentHash)
        val state = ReflectionHelpers.getStaticField<MutableStateFlow<UniSyncForegroundService.EngineState>>(
            UniSyncForegroundService::class.java, "mutableEngineState"
        )
        state.value = UniSyncForegroundService.EngineState.READY
        try {
            // Stop before JNI. The explicit share should still open the newly granted stream.
            val result = ClipboardCapture.capture(context, payload, "Android Share") { requested == null }
            assertEquals(CaptureResult.PAUSED, result)
            assertEquals("image/jpeg", requested)
        } finally {
            UniSyncForegroundService.resetLifecycleForTesting()
        }
    }

    @Test
    fun wildcardImageShareUsesImageStreamAndDoesNotRetryDeniedGrants() {
        val file = File(context.cacheDir, "typed-file").apply { writeBytes(byteArrayOf(-1, -40, -1, -32)) }
        val seen = mutableListOf<String>()
        registerProvider(object : FixtureProvider() {
            override fun getType(uri: Uri) = "application/vnd.fixture.gallery"
            override fun getStreamTypes(uri: Uri, mimeTypeFilter: String) = arrayOf("text/plain", "image/jpeg")
            override fun openTypedAssetFile(uri: Uri, mimeTypeFilter: String, opts: Bundle?): AssetFileDescriptor {
                seen += mimeTypeFilter
                if (uri.lastPathSegment == "denied") throw SecurityException()
                return AssetFileDescriptor(ParcelFileDescriptor.open(file, ParcelFileDescriptor.MODE_READ_ONLY), 0, file.length())
            }
        })
        val uri = Uri.parse("content://fixtures/virtual")
        val payload = Intent(Intent.ACTION_SEND).apply {
            type = "image/*"
            putExtra(Intent.EXTRA_STREAM, uri)
        }.sharePayload()
        val staged = ClipboardCapture.stageAttachment(context, uri, payload.advertisedTypes, context.cacheDir)
        assertEquals(listOf("image/jpeg"), seen)
        assertEquals("image/jpeg", staged.mimeType)
        assertArrayEquals(file.readBytes(), staged.file.readBytes())
        seen.clear()
        assertThrows(SecurityException::class.java) {
            ClipboardCapture.stageAttachment(context, Uri.parse("content://fixtures/denied"), payload.advertisedTypes, context.cacheDir)
        }
        assertEquals(listOf("image/jpeg"), seen)
        for (unsafe in listOf("file:///photo.jpg", "content://${fileProviderAuthority(context)}/private")) {
            assertThrows(IllegalArgumentException::class.java) {
                ClipboardCapture.stageAttachment(context, Uri.parse(unsafe), payload.advertisedTypes, context.cacheDir)
            }
        }
    }

    @Test
    fun oversizedImagesAndTextBeginningWithBmStayOnFilePath() {
        val file = File(context.cacheDir, "test").apply { writeText("BM notes for a meeting") }
        val attachment = LocalAttachment(file, "image/jpeg")
        assertNull(singleDesktopImage(listOf(attachment)))
        file.writeBytes(byteArrayOf(-1, -40, -1, -32))
        RandomAccessFile(file, "rw").use { it.setLength(16L * 1024 * 1024 + 1) }
        assertNull(singleDesktopImage(listOf(attachment)))
    }

    @Test
    fun streamsProviderBytesAndKeepsSameNamedAttachmentsDistinct() {
        val bytes = listOf("# First fixture\n".toByteArray(), "# Second fixture\n".toByteArray())
        val inputs = bytes.mapIndexed { index, value ->
            File(context.cacheDir, "source-$index").apply { writeBytes(value) }
        }
        val provider = object : FixtureProvider() {
            override fun getType(uri: Uri) = "text/markdown"
            override fun query(
                uri: Uri, projection: Array<out String>?, selection: String?,
                selectionArgs: Array<out String>?, sortOrder: String?
            ) = MatrixCursor(arrayOf(OpenableColumns.DISPLAY_NAME)).apply { addRow(arrayOf("README.md")) }
            override fun openFile(uri: Uri, mode: String): ParcelFileDescriptor =
                ParcelFileDescriptor.open(inputs[uri.lastPathSegment!!.toInt()], ParcelFileDescriptor.MODE_READ_ONLY)
        }
        registerProvider(provider)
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
    fun copiesOriginalGifFramesAndSupportedImageBytes() {
        val gifBytes = Base64.getDecoder().decode(
            "R0lGODlhAQABAIAAAP8AAAAA/yH5BAAKAAAALAAAAAABAAEAAAICRAEAIfkEAAoAAAAsAAAAAAEAAQAAAgJMAQA7"
        )
        val pngBytes = Base64.getDecoder().decode(
            "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+jRZkAAAAASUVORK5CYII="
        )
        val source = File(context.cacheDir, "source.gif").apply { writeBytes(gifBytes) }
        val provider = object : FixtureProvider() {
            override fun getType(uri: Uri) = "image/gif"
            override fun getStreamTypes(uri: Uri, mimeTypeFilter: String) = arrayOf("image/png")
            override fun query(
                uri: Uri, projection: Array<out String>?, selection: String?,
                selectionArgs: Array<out String>?, sortOrder: String?
            ) = MatrixCursor(arrayOf(OpenableColumns.DISPLAY_NAME)).apply { addRow(arrayOf("source.gif")) }
            override fun openFile(uri: Uri, mode: String): ParcelFileDescriptor =
                ParcelFileDescriptor.open(source, ParcelFileDescriptor.MODE_READ_ONLY)
        }
        registerProvider(provider)
        val stage = context.cacheDir.resolve("synthetic-stage").apply { mkdirs() }
        val imported = ClipboardCapture.stageAttachment(context, Uri.parse("content://fixtures/animation"), emptyList(), stage)
        assertEquals("image/gif", imported.mimeType)
        assertNull(singleDesktopImage(listOf(imported)))
        assertNull(desktopImageBytes(imported.file))
        assertArrayEquals(gifBytes, imported.file.readBytes())
        // The fixture contains two GIF image descriptors with distinct pixel data.
        assertEquals(2, imported.file.readBytes().count { it == 0x2c.toByte() })

        val png = File(stage, "source.png").apply { writeBytes(pngBytes) }
        val image = requireNotNull(desktopImageBytes(png))
        assertEquals("image/png", image.second)
        assertArrayEquals(pngBytes, image.first)
    }

    @Test
    fun typedOpenPrefersRequestedPdfAndAddsMissingExtension() {
        val pdf = File(context.cacheDir, "synthetic.pdf").apply { writeText("%PDF-1.7 Synthetic fixture") }
        val text = File(context.cacheDir, "synthetic.txt").apply { writeText("Synthetic alternative") }
        val seen = mutableListOf<String>()
        val provider = object : FixtureProvider() {
            override fun getType(uri: Uri): String =
                if (uri.lastPathSegment == "virtual") "application/vnd.fixture.document" else "application/pdf"

            override fun getStreamTypes(uri: Uri, mimeTypeFilter: String): Array<String>? =
                if (uri.lastPathSegment == "virtual") arrayOf("text/plain", "application/pdf", "image/png") else null

            override fun query(
                uri: Uri, projection: Array<out String>?, selection: String?,
                selectionArgs: Array<out String>?, sortOrder: String?
            ) = MatrixCursor(arrayOf(OpenableColumns.DISPLAY_NAME)).apply { addRow(arrayOf("Report")) }

            override fun openFile(uri: Uri, mode: String): ParcelFileDescriptor =
                ParcelFileDescriptor.open(pdf, ParcelFileDescriptor.MODE_READ_ONLY)

            override fun openTypedAssetFile(uri: Uri, mimeTypeFilter: String, opts: Bundle?): AssetFileDescriptor {
                seen += mimeTypeFilter
                val file = if (uri.lastPathSegment != "virtual" || mimeTypeFilter == "application/pdf") pdf else text
                return AssetFileDescriptor(ParcelFileDescriptor.open(file, ParcelFileDescriptor.MODE_READ_ONLY), 0, file.length())
            }
        }
        registerProvider(provider)
        shadowOf(MimeTypeMap.getSingleton()).addExtensionMimeTypeMapping("pdf", "application/pdf")
        val stage = context.cacheDir.resolve("synthetic-stage").apply { mkdirs() }
        val virtualUri = Uri.parse("content://fixtures/virtual")
        val payload = Intent(Intent.ACTION_SEND).apply {
            type = "application/pdf"
            clipData = ClipData("Report", arrayOf("text/plain", "application/pdf", "image/png"), ClipData.Item(virtualUri))
        }.sharePayload()
        val virtual = ClipboardCapture.stageAttachment(context, virtualUri, payload.advertisedTypes, stage)
        assertEquals(listOf("application/pdf"), seen)
        assertEquals("Report.pdf", virtual.file.name)
        assertEquals("application/pdf", mimeForName(virtual.file.name))
        assertArrayEquals(pdf.readBytes(), virtual.file.readBytes())

        val raw = ClipboardCapture.stageAttachment(context, Uri.parse("content://fixtures/raw"), emptyList(), stage)
        assertEquals("Report (2).pdf", raw.file.name)
        assertEquals("application/pdf", raw.mimeType)
        assertEquals("Report.original", attachmentName("Report.original", "attachment", "application/pdf"))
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
    fun emptyReadRetriesOnceWhileStillFocused() = runBlocking {
        clipboard.clearPrimaryClip()
        val empty = ClipboardCapture.read(context)
        assertEquals(null to CaptureResult.EMPTY, empty)
        clipboard.setPrimaryClip(ClipData.newPlainText("Other app", "Late fixture"))
        var focusChecks = 0
        val (retry, _) = ClipboardCapture.retryEmptyRead(context, empty) {
            focusChecks += 1
            true
        }
        assertEquals("Late fixture", retry?.text?.single()?.text)
        assertEquals(2, focusChecks)
    }

    @Test
    fun emptyReadDoesNotRetryAfterFocusIsLost() = runBlocking {
        clipboard.clearPrimaryClip()
        val empty = ClipboardCapture.read(context)
        clipboard.setPrimaryClip(ClipData.newPlainText("Other app", "Late fixture"))
        var hasFocus = true
        val retry = ClipboardCapture.retryEmptyRead(context, empty) {
            hasFocus.also { hasFocus = false }
        }
        assertEquals(null to CaptureResult.EMPTY, retry)
    }

    @Test
    fun validOwnAndSensitiveReadsNeverRetry() = runBlocking {
        clipboard.setPrimaryClip(ClipData.newPlainText("Other app", "Original fixture"))
        val valid = ClipboardCapture.read(context)
        assertEquals("Original fixture", valid.first?.text?.single()?.text)

        context.writeTextClip("UniSync", "Own fixture")
        val own = ClipboardCapture.read(context)
        assertEquals(CaptureResult.SKIPPED, own.second)

        clipboard.setPrimaryClip(ClipData.newPlainText("Other app", "Sensitive fixture").apply {
            description.extras = PersistableBundle().apply { putBoolean("android.content.extra.IS_SENSITIVE", true) }
        })
        val sensitive = ClipboardCapture.read(context)
        assertEquals(CaptureResult.SKIPPED, sensitive.second)

        for (initial in listOf(valid, own, sensitive)) {
            assertEquals(initial, ClipboardCapture.retryEmptyRead(context, initial) {
                error("A completed clipboard read must not schedule a retry")
            })
        }
    }

    @Test
    fun incomingFilesAndImagesLeaveUserClipboardIntact() {
        setLocalClipboard("Keep this", revision = 1)
        context.applyIncomingClipboard(item("File", "README.md"), revision = 2, allowEmptyClipboard = true)
        context.applyIncomingClipboard(item("Image", "photo.png"), revision = 2, allowEmptyClipboard = true)
        assertEquals("Keep this", clipboard.primaryClip?.getItemAt(0)?.text)

        context.applyIncomingClipboard(item("Url", "https://example.test/remote"), revision = 2, allowEmptyClipboard = true)
        val clip = requireNotNull(clipboard.primaryClip)
        assertEquals("https://example.test/remote", clip.getItemAt(0).text)
        assertTrue(clip.description.shouldSkipCapture())
    }

    @Test
    fun newerLocalClipboardWinsOverQueuedRemoteText() {
        setLocalClipboard("Newer local copy", revision = 3)
        context.applyIncomingClipboard(item("Text", "Remote text"), revision = 2, allowEmptyClipboard = true)
        assertEquals("Newer local copy", clipboard.primaryClip?.getItemAt(0)?.text)
        context.applyIncomingClipboard(item("Text", "Equal revision"), revision = 3, allowEmptyClipboard = true)
        assertEquals("Newer local copy", clipboard.primaryClip?.getItemAt(0)?.text)
    }

    @Test
    fun deferredRemoteTextDoesNotReplaceAnUnknownClipboard() {
        clipboard.clearPrimaryClip()
        context.applyIncomingClipboard(item("Text", "Deferred"), revision = 2, allowEmptyClipboard = false)
        assertNull(clipboard.primaryClip)
        context.applyIncomingClipboard(item("Text", "Eligible"), revision = 3, allowEmptyClipboard = true)
        assertEquals("Eligible", clipboard.primaryClip?.getItemAt(0)?.text)
    }

    @Test
    fun sharedUnlimitedPolicyPreservesLocalLegacyChoice() {
        val state = parseClipboardDownloadPolicyState(JSONObject(
            """{
                "local":{"mode":"size_limit","limit_bytes":10485760},
                "shared":{"mode":"size_limit","limit_bytes":9007199254740991},
                "effective":{"mode":"size_limit","limit_bytes":9007199254740991},
                "uses_shared":true
            }"""
        ))
        assertEquals(10_485_760L, state.local.limitBytes)
        assertTrue(state.effective.unlimited)
        assertEquals(state.shared, state.effective)
    }

    @Test
    fun policyUsesEffectiveRuleEvenWhenDifferentFromLocal() {
        val state = parseClipboardDownloadPolicyState(JSONObject(
            """{
                "local":{"mode":"off","limit_bytes":0},
                "shared":{"mode":"size_limit","limit_bytes":104857600},
                "effective":{"mode":"size_limit","limit_bytes":104857600},
                "uses_shared":true
            }"""
        ))
        assertEquals(ClipboardDownloadMode.OFF, state.local.mode)
        assertFalse(state.local.allowsTextPaste)
        assertEquals(104_857_600L, state.effective.limitBytes)
        assertTrue(state.effective.allowsTextPaste)
        assertTrue(state.usesShared)
        assertEquals(state.shared, state.effective)
    }

    private fun setLocalClipboard(text: String, revision: Long) {
        clipboard.setPrimaryClip(ClipData.newPlainText("Other app", text))
        ReflectionHelpers.callInstanceMethod<Void>(
            clipboard.primaryClipDescription,
            "setTimestamp",
            ReflectionHelpers.ClassParameter.from(Long::class.javaPrimitiveType, revision)
        )
    }

    // AndroidX Core 1.15 compares canonical paths with a literal '/' boundary.
    // Normalize the host separator before the real FileProvider checks both paths.
    @Implements(FileProvider::class, isInAndroidSdk = false)
    class HostFileProvider {
        companion object {
            @JvmStatic
            @Implementation
            fun removeTrailingSlash(path: String): String = Shadow.directlyOn(
                FileProvider::class.java, "removeTrailingSlash",
                ReflectionHelpers.ClassParameter.from(String::class.java, path.replace(File.separatorChar, '/'))
            )
        }
    }

    @Test
    @Config(shadows = [HostFileProvider::class])
    fun receivedMarkdownUsesNativeFileActions() = runBlocking {
        val bytes = "# Synthetic test document\n".toByteArray()
        val file = receivedFilesDirectory(context).apply { mkdirs() }.resolve("README.md").apply { writeBytes(bytes) }
        val attachment = receivedAttachment(context, file.path)
        val sibling = receivedFilesDirectory(context).resolveSibling("received-files-private/README.md")
        assertThrows(IllegalArgumentException::class.java) {
            FileProvider.getUriForFile(context, fileProviderAuthority(context), sibling)
        }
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

    private fun registerProvider(provider: ContentProvider) {
        provider.attachInfo(context, ProviderInfo().apply {
            authority = "fixtures"
            packageName = context.packageName
            applicationInfo = context.applicationInfo
            exported = true
        })
        ShadowContentResolver.registerProviderInternal("fixtures", provider)
    }

    private abstract class FixtureProvider : ContentProvider() {
        override fun onCreate() = true
        override fun query(
            uri: Uri, projection: Array<out String>?, selection: String?,
            selectionArgs: Array<out String>?, sortOrder: String?
        ): MatrixCursor? = null
        override fun insert(uri: Uri, values: ContentValues?): Uri? = null
        override fun update(uri: Uri, values: ContentValues?, selection: String?, selectionArgs: Array<out String>?) = 0
        override fun delete(uri: Uri, selection: String?, selectionArgs: Array<out String>?) = 0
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
