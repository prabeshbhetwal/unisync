package org.unisync.android.clipboard

import android.content.ContentValues
import android.graphics.Bitmap
import android.net.Uri
import android.os.Build
import android.provider.MediaStore
import android.provider.MediaStore.Images.Media
import android.system.Os
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.unit.IntSize
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.filters.SdkSuppress
import androidx.test.platform.app.InstrumentationRegistry
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.cancelAndJoin
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withTimeout
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.unisync.android.nativebridge.PasteItem
import org.unisync.android.nativebridge.PeerInfo
import org.unisync.android.nativebridge.UniSyncBridge
import org.unisync.android.ui.components.ClipZoom
import org.unisync.android.ui.components.decodeZoomRegion
import org.unisync.android.ui.screens.ShareFileTransport
import org.unisync.android.ui.screens.ShareSheetRepository
import org.unisync.android.ui.theme.UniSyncPrefs
import java.io.File
import java.net.DatagramSocket
import java.net.Socket
import java.nio.file.Files
import java.security.MessageDigest
import java.util.UUID
import kotlin.random.Random

/** Uses only this package's own MediaStore rows. No Gallery or clipboard permissions are needed. */
@RunWith(AndroidJUnit4::class)
@SdkSuppress(minSdkVersion = 30)
class ScreenshotDeviceTest {
    private val context = InstrumentationRegistry.getInstrumentation().targetContext
    private val owned = mutableListOf<Uri>()

    private fun png(dir: File, height: Int): File {
        val file = File(dir, "fixture-$height.png")
        val image = Bitmap.createBitmap(1080, height, Bitmap.Config.ARGB_8888)
        try {
            // Distinct scan lines, including an incompressible long image over the JNI byte-array limit.
            val random = Random(height)
            val row = IntArray(image.width)
            for (y in 0 until height) {
                for (x in row.indices) row[x] = random.nextInt() or 0xff000000.toInt()
                if (y == height - 1) row.fill(0xff12834e.toInt())
                image.setPixels(row, 0, row.size, 0, y, row.size, 1)
            }
            file.outputStream().use { check(image.compress(Bitmap.CompressFormat.PNG, 100, it)) }
        } finally {
            image.recycle()
        }
        return file
    }

    private fun publish(file: File, replace: Uri? = null): Uri {
        val resolver = context.contentResolver
        val values = ContentValues().apply { put(Media.IS_PENDING, 1) }
        val uri = if (replace == null) {
            values.put(Media.DISPLAY_NAME, "Screenshot_${UUID.randomUUID()}.png")
            values.put(Media.MIME_TYPE, "image/png")
            values.put(Media.RELATIVE_PATH, "Pictures/Screenshots/")
            values.put(Media.DATE_TAKEN, System.currentTimeMillis())
            checkNotNull(resolver.insert(Media.getContentUri(MediaStore.VOLUME_EXTERNAL_PRIMARY), values))
                .also { owned.add(it) }
        } else {
            check(replace in owned && resolver.update(replace, values, null, null) == 1)
            replace
        }
        checkNotNull(resolver.openOutputStream(uri, "wt")).use { out -> file.inputStream().use { it.copyTo(out) } }
        val ready = ContentValues().apply { put(Media.IS_PENDING, 0) }
        assertEquals(1, resolver.update(uri, ready, null, null))
        return uri
    }

    private fun digest(file: File): ByteArray {
        val hash = MessageDigest.getInstance("SHA-256")
        val buffer = ByteArray(64 * 1024)
        file.inputStream().use { input ->
            while (true) {
                val count = input.read(buffer)
                if (count < 0) break
                hash.update(buffer, 0, count)
            }
        }
        return hash.digest()
    }

    private suspend fun awaitOriginal(expected: File): PasteItem {
        withTimeout(45_000) {
            while (UniSyncBridge.searchItems().none { it.totalSizeBytes == expected.length() }) delay(200)
        }
        val clip = UniSyncBridge.searchItems().single { it.totalSizeBytes == expected.length() }
        assertEquals("Image", clip.primaryType)
        assertArrayEquals(digest(expected), digest(ClipboardFiles.get(context, clip).single().file))
        return clip
    }

    @Test
    fun consecutiveScreenshotsAndInPlaceScrollUseTheCompleteOriginal() = runBlocking(Dispatchers.IO) {
        check(context.packageName == "org.unisync.android.isolated")
        check(screenshotPermissions.none { context.checkSelfPermission(it) == android.content.pm.PackageManager.PERMISSION_GRANTED })
        check(!UniSyncPrefs.copyScreenshots(context) && !UniSyncPrefs.shareScreenshots(context))
        val hostPort = InstrumentationRegistry.getArguments().getString("receiverPort")?.toInt()
        if (hostPort != null) check(Build.HARDWARE in setOf("ranchu", "goldfish"))
        Os.setenv("UNISYNC_DISABLE_MDNS", "1", true)
        Os.setenv("UNISYNC_DISABLE_IROH", "1", true)
        Os.setenv("UNISYNC_LOOPBACK_ONLY", if (hostPort == null) "1" else "0", true)
        val dir = Files.createTempDirectory(context.filesDir.toPath(), "capture-").toFile()
        try {
            val port = DatagramSocket(0).use { it.localPort }
            check(UniSyncBridge.start(dir.resolve("profile").path, "Android fixture", port).optBoolean("ok"))
            val first = png(dir, 128)
            val second = png(dir, 256)
            val scroll = png(dir, 6000)
            check(scroll.length() in (MAX_IMAGE_BYTES + 1)..MAX_SCREENSHOT_BYTES)
            publish(png(dir, 64)) // Pre-existing screenshot must stay out of history.
            val watcher = launch(start = CoroutineStart.UNDISPATCHED) { watchScreenshots(context) { true } }
            val original = try {
                publish(first)
                val firstClip = awaitOriginal(first)
                val secondUri = publish(second)
                awaitOriginal(second)
                // Simulate an OEM extending an already saved image without inserting another row.
                publish(scroll, replace = secondUri)
                val complete = awaitOriginal(scroll)
                val last = checkNotNull(decodeZoomRegion(
                    ClipboardFiles.get(context, complete).single().file,
                    IntSize(1080, 2000), IntSize(540, 3000), ClipZoom(3f, Offset(0f, -2000f))
                )).bitmap
                assertEquals(1080, last.width)
                assertEquals(2000, last.height)
                assertEquals(0xff12834e.toInt(), last.getPixel(0, last.height - 1))
                last.recycle()
                for (pinned in listOf(true, false)) {
                    check(UniSyncBridge.setPinned(firstClip.id, pinned).optBoolean("ok"))
                }
                check(UniSyncBridge.deleteItem(firstClip.id).optBoolean("ok"))
                check(UniSyncBridge.restoreItem(firstClip.id).optBoolean("ok"))
                val history = UniSyncBridge.searchItems()
                assertEquals(3, history.size)
                assertEquals(firstClip.copiedMs, history.single { it.id == firstClip.id }.copiedMs)
                complete
            } finally {
                watcher.cancelAndJoin()
            }
            if (hostPort != null) sendToEmulatorHost(original, digest(scroll), hostPort)
        } finally {
            UniSyncBridge.stop()
            owned.forEach { context.contentResolver.delete(it, null, null) }
            dir.deleteRecursively()
        }
    }

    // Optional localhost fixture in unisync-core/tests/clipboard_download.rs. Never address a LAN device.
    private suspend fun sendToEmulatorHost(clip: PasteItem, hash: ByteArray, port: Int) {
        val host = "10.0.2.2"
        Socket(host, port).use { socket ->
            socket.soTimeout = 10_000
            socket.getOutputStream().write(hash)
            val (quic, code) = socket.getInputStream().bufferedReader().readLine().split(' ')
            val paired = UniSyncBridge.pairWithPin("$host:$quic", code)
            check(paired.optBoolean("ok")) { "Could not pair the emulator with the local fixture" }
            val selected = paired.getJSONObject("data").getString("peer_id")
            val peers = checkNotNull(UniSyncBridge.getStatus()).peers.filterNot { it.isSelf }
            assertEquals(2, peers.size)
            sendTwice(clip, peers.single { it.deviceId == selected })
            socket.getOutputStream().write(1) // Keep the receiver online until the phone confirms both sends.
        }
    }

    private suspend fun sendTwice(clip: PasteItem, mac: PeerInfo) {
        val selected = mac.deviceId
        val repository = ShareSheetRepository(files = ShareFileTransport(awaitEngine = { UniSyncBridge.getStatus() != null }))
        val batch = ShareBatch(listOf(ShareCaptureDetails(clip, null)))
        repeat(2) { index ->
            val result = repository.sendCircle(context, batch, listOf(mac), "")
            assertEquals(result.message, setOf(selected), result.offeredFilePeers)
            withTimeout(45_000) {
                while (UniSyncBridge.listTransfers().count {
                    it.peerDeviceId == selected && it.direction == "outgoing" && it.status == "completed"
                } != index + 1) delay(200)
            }
            assertEquals(index + 1, UniSyncBridge.listTransfers().size)
        }
    }
}
