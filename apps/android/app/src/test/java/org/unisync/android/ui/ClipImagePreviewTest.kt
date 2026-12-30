package org.unisync.android.ui

import android.graphics.Bitmap
import android.webkit.MimeTypeMap
import androidx.compose.foundation.Image
import androidx.compose.foundation.layout.size
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.ui.Modifier
import androidx.compose.ui.test.isDisplayed
import androidx.compose.ui.test.junit4.createComposeRule
import androidx.compose.ui.test.onNodeWithContentDescription
import androidx.compose.ui.test.performClick
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.runBlocking
import org.json.JSONArray
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import org.unisync.android.clipboard.MAX_IMAGE_BYTES
import org.unisync.android.nativebridge.UniSyncBridge
import org.unisync.android.testClip
import org.unisync.android.ui.components.ClipCard
import org.unisync.android.ui.screens.QuickShelfCodec
import org.unisync.android.ui.state.ImageThumbnailCache
import org.unisync.android.ui.state.rememberClipImagePreview
import org.unisync.android.ui.state.rememberImageFiles
import java.io.ByteArrayOutputStream
import java.util.Base64
import java.util.concurrent.atomic.AtomicInteger

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class ClipImagePreviewTest {
    @get:Rule val compose = createComposeRule()

    private val png = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAIAAACQd1PeAAAADElEQVR4nGP4r8IAAANJASTMABvUAAAAAElFTkSuQmCC"

    @Test
    fun largeBundlesReadOnlyTheVisibleImagePageAndRetainNativeIndexes() {
        val item = QuickShelfCodec.parseShelfClip(JSONObject()
            .put("id", "spilled").put("primary_type", "File").put("blob_cached", true)
            .put("manifest_spilled", true)).pasteItem
        val position = mutableIntStateOf(0)
        val retry = mutableIntStateOf(0)
        val failed = java.util.concurrent.atomic.AtomicBoolean()
        val reads = java.util.concurrent.CopyOnWriteArrayList<Int>()
        val displayed = AtomicInteger(-1)
        UniSyncBridge.workspaceInvokerForTesting = { operation, raw ->
            check(operation == "workspace.imageFiles")
            val offset = JSONObject(raw).getInt("offset")
            reads += offset
            if (offset == 12 && reads.size == 2) error("temporary read failure")
            """{"ok":true,"data":{"total":13,"entries":[{"index":${offset + 4},"relative_path":"image.jpg"}]}}"""
        }
        try {
            compose.setContent {
                val page = rememberImageFiles(item, position.intValue, retry.intValue)
                displayed.set(page.files.firstOrNull()?.index ?: -1)
                failed.set(page.failed)
            }
            compose.waitUntil(5_000) { displayed.get() == 4 }
            compose.runOnIdle { position.intValue = 12 }
            compose.waitForIdle()
            compose.waitUntil(5_000) { failed.get() }
            assertEquals(4, displayed.get())
            compose.runOnIdle { retry.intValue++ }
            compose.waitForIdle()
            compose.waitUntil(5_000) { displayed.get() == 16 }
            assertEquals(listOf(0, 12, 12), reads.toList())
        } finally {
            UniSyncBridge.resetTestingHooks()
        }
    }

    @Test
    fun tappingSecondThumbnailOpensThatImage() {
        val item = testClip("", id = "pair").copy(
            primaryType = "File", fileName = "2 files", blobCached = true,
            imageFiles = listOf(IndexedValue(1, "one.png"), IndexedValue(3, "two.png"))
        )
        val opened = AtomicInteger(-1)
        compose.setContent {
            ClipCard(
                item, "phone", item.updatedMs, {}, {}, {}, {}, {}, {}, {},
                onOpenImage = { opened.set(it) }
            )
        }
        val second = compose.onNodeWithContentDescription("two.png", useUnmergedTree = true)
        compose.waitUntil(5_000) { second.isDisplayed() }
        second.performClick()
        assertEquals(1, opened.get())
    }

    @Test
    fun fileCardDisplaysItsInlineImageThumbnail() {
        val item = testClip("fixture", id = "inline-file").copy(
            primaryType = "File",
            fileName = "fixture.png",
            mimeType = "image/png",
            blobCached = false,
            thumbnailB64 = png
        )
        compose.setContent {
            ClipCard(
                item = item,
                thisDeviceId = "phone",
                nowMs = item.updatedMs,
                onCopy = {},
                onTogglePin = {},
                onShare = {},
                onDelete = {},
                onOpenDetail = {},
                onOpenLink = {},
                onCopyFencedCode = {}
            )
        }
        val preview = compose.onNodeWithContentDescription("Image preview: fixture.png", useUnmergedTree = true)
        compose.waitUntil(5_000) { preview.isDisplayed() }
    }

    @Test
    fun visibleScreenshotLoadsWhenItsBlobArrivesAndCanRetryAnUnavailableRead() {
        val original = Base64.getDecoder().decode(png)
        val clip = mutableStateOf(testClip("", id = "late-image").copy(
            primaryType = "Image",
            sourceAppName = "SnippingTool",
            fileName = "synthetic-screenshot.png",
            blobCached = false,
            totalSizeBytes = 449 * 1024L
        ))
        val retry = mutableIntStateOf(0)
        val attempts = AtomicInteger()
        compose.setContent {
            val preview = rememberClipImagePreview(clip.value, retry = retry.intValue) { id, index, limit ->
                assertEquals("late-image", id)
                assertNull(index)
                assertEquals(MAX_IMAGE_BYTES, limit)
                if (attempts.incrementAndGet() == 1) null else original
            }
            preview.bitmap?.let { Image(it, "Loaded screenshot", Modifier.size(48.dp)) }
        }
        val preview = compose.onNodeWithContentDescription("Loaded screenshot")
        preview.assertDoesNotExist()
        compose.runOnIdle {
            assertEquals(0, attempts.get())
            clip.value = clip.value.copy(blobCached = true)
        }
        compose.waitForIdle()
        compose.waitUntil(5_000) { attempts.get() > 0 }
        preview.assertDoesNotExist()
        compose.runOnIdle { retry.intValue++ }
        compose.waitUntil(5_000) { preview.isDisplayed() }
        compose.runOnIdle {
            assertEquals(2, attempts.get())
            clip.value = clip.value.copy(blobCached = false)
        }
        preview.assertDoesNotExist()
    }

    @Test
    fun aMixedBundleSkipsNonImagesAndCorruptImagesAndSamplesItsFirstReadableImage() = runBlocking {
        shadowOf(MimeTypeMap.getSingleton()).addExtensionMimeTypeMapping("png", "image/png")
        val entries = JSONArray()
            .put(JSONObject().put("relative_path", "folder.png").put("is_dir", true))
            .put(JSONObject().put("relative_path", "folder.png/notes.txt"))
            .put(JSONObject().put("relative_path", "folder.png/broken.png"))
            .put(JSONObject().put("relative_path", "folder.png/cover.png"))
        val item = QuickShelfCodec.parseShelfClip(JSONObject()
            .put("id", "mixed-bundle")
            .put("primary_type", "File")
            .put("file_name", "4 files")
            .put("total_size_bytes", MAX_IMAGE_BYTES + 1)
            .put("blob_cached", true)
            .put("file_entries", entries)
        ).pasteItem
        assertEquals(listOf(2, 3), item.imageFiles.map { it.index })
        assertEquals("folder.png/cover.png", item.imageFiles.last().value)
        val source = Bitmap.createBitmap(1400, 800, Bitmap.Config.ARGB_8888)
        val encoded = ByteArrayOutputStream().use {
            check(source.compress(Bitmap.CompressFormat.PNG, 100, it))
            source.recycle()
            it.toByteArray()
        }
        val reads = mutableListOf<Int?>()
        val read: (String, Int?, Long) -> ByteArray? = { id, index, limit ->
            assertEquals(item.id, id)
            assertEquals(MAX_IMAGE_BYTES, limit)
            reads += index
            if (index == 2) "Invalid image bytes".encodeToByteArray() else encoded
        }
        val thumb = ImageThumbnailCache.loadOriginal(item, detail = false, readComponent = read)
        val viewer = ImageThumbnailCache.loadOriginal(item, detail = true, readComponent = read)
        assertEquals(listOf(2, 3, 2, 3), reads)
        assertNotNull(thumb)
        assertEquals(350, thumb!!.width)
        assertEquals(200, thumb.height)
        assertNotNull(viewer)
        assertEquals(1400, viewer!!.width)
        assertEquals(800, viewer.height)
    }

    @Test
    fun unavailableLargeAndNonImageOriginalsStayUnread() = runBlocking {
        shadowOf(MimeTypeMap.getSingleton()).addExtensionMimeTypeMapping("png", "image/png")
        val item = testClip("", id = "bounded-preview").copy(primaryType = "File", fileName = "fixture.png", totalSizeBytes = 64)
        var attempts = 0
        listOf(
            item.copy(blobCached = false),
            item.copy(totalSizeBytes = MAX_IMAGE_BYTES + 1),
            item.copy(fileName = "document.pdf")
        ).forEach { candidate ->
            assertNull(ImageThumbnailCache.loadOriginal(candidate, detail = false) { _, _, _ ->
                attempts++
                null
            })
        }
        assertEquals(0, attempts)
    }
}
