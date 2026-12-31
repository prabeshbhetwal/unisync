package org.unisync.android.clipboard

import android.content.ContentValues
import android.graphics.Bitmap
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.os.SystemClock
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
import kotlinx.coroutines.withTimeoutOrNull
import org.junit.After
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.unisync.android.nativebridge.FileTransfer
import org.unisync.android.nativebridge.PasteItem
import org.unisync.android.nativebridge.PeerInfo
import org.unisync.android.nativebridge.UniSyncBridge
import org.unisync.android.ui.components.ClipZoom
import org.unisync.android.ui.components.decodeZoomRegion
import org.unisync.android.ui.screens.ShareSheetRepository
import org.unisync.android.ui.screens.buildSections
import org.unisync.android.ui.state.ImageThumbnailCache
import org.unisync.android.ui.state.PendingDeletes
import org.unisync.android.ui.theme.UniSyncPrefs
import java.io.File
import java.io.RandomAccessFile
import java.net.DatagramSocket
import java.net.Socket
import java.nio.file.Files
import java.security.MessageDigest
import java.time.Instant
import java.time.ZoneId
import java.time.format.DateTimeFormatter
import java.util.Locale
import java.util.UUID
import kotlin.random.Random

/** Uses only this package's own MediaStore rows. No Gallery or clipboard permissions are needed. */
@RunWith(AndroidJUnit4::class)
@SdkSuppress(minSdkVersion = 30)
class ScreenshotDeviceTest {
    private val context = InstrumentationRegistry.getInstrumentation().targetContext
    private val owned = mutableListOf<Uri>()
    private val materialized = mutableSetOf<UUID>()

    // JUnit runs this even if native shutdown fails and reports a cleanup failure
    // alongside the original assertion. Always attempt every URI we created.
    @After
    fun removeTestImages() {
        val removed = owned.map { uri ->
            runCatching { context.contentResolver.delete(uri, null, null) }.getOrDefault(0)
        }
        check(removed.all { it == 1 }) { "Could not clean up every test image" }
    }

    private fun imageFile(dir: File, height: Int, jpeg: Boolean = false): File {
        val extension = if (jpeg) "jpg" else "png"
        val file = File(dir, "fixture-$height.$extension")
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
            val format = if (jpeg) Bitmap.CompressFormat.JPEG else Bitmap.CompressFormat.PNG
            file.outputStream().use { check(image.compress(format, 100, it)) }
            // A vendor trailer can move the JPEG end marker beyond the last 64 KiB.
            if (jpeg) file.appendBytes(ByteArray(65_536) + "SEFT".encodeToByteArray())
        } finally {
            image.recycle()
        }
        return file
    }

    private fun publish(file: File, replace: Uri? = null, takenMs: Long = System.currentTimeMillis()): Uri {
        val resolver = context.contentResolver
        val values = ContentValues().apply { put(Media.IS_PENDING, 1) }
        val uri = if (replace == null) {
            // MediaStore can discard DATE_TAKEN on close. Mirror Samsung's name with second precision.
            val stamp = Instant.ofEpochMilli(takenMs).atZone(ZoneId.systemDefault())
                .format(DateTimeFormatter.ofPattern("yyyyMMdd_HHmmss", Locale.ROOT))
            values.put(Media.DISPLAY_NAME, "Screenshot_${stamp}_${UUID.randomUUID()}.${file.extension}")
            values.put(Media.MIME_TYPE, mimeForName(file.name))
            values.put(Media.RELATIVE_PATH, "Pictures/Screenshots/")
            values.put(Media.DATE_TAKEN, takenMs)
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
            while (UniSyncBridge.searchItems().none { it.totalSizeBytes == expected.length() }) delay(25)
        }
        val clip = UniSyncBridge.searchItems().single { it.totalSizeBytes == expected.length() }
        assertEquals("Image", clip.primaryType)
        assertEquals(mimeForName(expected.name), clip.mimeType)
        materialized.add(UUID.fromString(clip.id))
        assertArrayEquals(digest(expected), digest(ClipboardFiles.get(context, clip).single().file))
        return clip
    }

    @Test
    fun consecutiveScreenshotsAndInPlaceScrollUseTheCompleteOriginal() = runBlocking(Dispatchers.IO) {
        check(context.packageName == "org.unisync.android.isolated")
        check(screenshotPermissions.none { context.checkSelfPermission(it) == android.content.pm.PackageManager.PERMISSION_GRANTED })
        check(!UniSyncPrefs.copyScreenshots(context) && !UniSyncPrefs.shareScreenshots(context))
        val args = InstrumentationRegistry.getArguments()
        val hostPort = args.getString("receiverPort")?.toInt()
        val lan = args.getString("receiverLan")?.let {
            val address = android.net.InetAddresses.parseNumericAddress(it)
            check(hostPort != null && address is java.net.Inet4Address && address.isSiteLocalAddress)
            checkNotNull(address.hostAddress)
        }
        if (hostPort != null && lan == null) check(Build.HARDWARE in setOf("ranchu", "goldfish"))
        Os.setenv("UNISYNC_DISABLE_MDNS", "1", true)
        Os.setenv("UNISYNC_DISABLE_IROH", "1", true)
        Os.setenv("UNISYNC_LOOPBACK_ONLY", if (hostPort == null) "1" else "0", true)
        val dir = Files.createTempDirectory(context.filesDir.toPath(), "capture-").toFile()
        val previousStages = SendStageManager.rootDir(context).listFiles().orEmpty().toSet()
        try {
            val port = DatagramSocket(0).use { it.localPort }
            check(UniSyncBridge.start(dir.resolve("profile").path, "Android fixture", port).optBoolean("ok"))
            val first = imageFile(dir, 128, jpeg = true)
            val second = imageFile(dir, 256)
            val partial = second.copyTo(File(dir, "partial.png"))
            RandomAccessFile(partial, "rw").use { it.setLength(it.length() - 12) } // No IEND chunk.
            val scroll = imageFile(dir, 6000)
            check(scroll.length() in (MAX_IMAGE_BYTES + 1)..MAX_SCREENSHOT_BYTES)
            publish(imageFile(dir, 64)) // Pre-existing screenshot must stay out of history.
            val session = ScreenshotSession()
            launch(start = CoroutineStart.UNDISPATCHED) {
                watchScreenshots(context, session = session) { true }
            }.cancelAndJoin()
            session.lock()
            // Publish in the simulated unlock second, before the new observer can register.
            val unlockedAt = System.currentTimeMillis().let { if (it % 1000L == 0L) it + 1 else it }
            val rounded = unlockedAt / 1000 * 1000
            publish(first, takenMs = rounded)
            val publishedAt = SystemClock.elapsedRealtime()
            val watcher = launch(start = CoroutineStart.UNDISPATCHED) {
                watchScreenshots(context, unlockedAt, session) { true }
            }
            val originals = try {
                val firstClip = awaitOriginal(first)
                val firstMs = SystemClock.elapsedRealtime() - publishedAt
                assertEquals(rounded, firstClip.copiedMs)
                // Exercise a separate, unambiguous capture second for the scrolling image.
                delay((rounded + 1_000 - System.currentTimeMillis()).coerceAtLeast(0L))
                // Expose a second row as complete while the writer is still finishing the PNG.
                val secondUri = publish(partial)
                delay(200)
                assertEquals(listOf(firstClip.id), UniSyncBridge.searchItems().map { it.id })
                publish(second, replace = secondUri)
                val readyAt = SystemClock.elapsedRealtime()
                val initial = awaitOriginal(second)
                val secondMs = SystemClock.elapsedRealtime() - readyAt
                InstrumentationRegistry.getInstrumentation().sendStatus(2, Bundle().apply {
                    putLong("unlockShotPublishedToVerifiedClipMs", firstMs)
                    putLong("publishedToVerifiedClipMs", secondMs)
                })
                // Simulate an OEM extending an already saved image without inserting another row.
                publish(scroll, replace = secondUri)
                val complete = awaitOriginal(scroll)
                assertTrue(UniSyncBridge.searchItems().none { it.id == initial.id })
                val source = ClipboardFiles.get(context, complete).single().file
                checkNotNull(ImageThumbnailCache.decodeThumbnail(complete.id, complete.thumbnailB64))
                val preview = checkNotNull(ImageThumbnailCache.loadLargeDetail(complete) { source })
                val view = IntSize(1080, 2000)
                val size = IntSize(preview.width, preview.height)
                val zoom = ClipZoom().transform(view, size, Offset(540f, 2000f), Offset.Zero, 3f)
                val last = checkNotNull(decodeZoomRegion(source, view, size, zoom)).bitmap
                assertEquals(1080, last.width)
                assertEquals(2000, last.height)
                assertEquals(0xff12834e.toInt(), last.getPixel(0, last.height - 1))
                last.recycle()
                for (pinned in listOf(true, false)) {
                    check(UniSyncBridge.setPinned(firstClip.id, pinned))
                    val updated = UniSyncBridge.searchItems().single { it.id == firstClip.id }
                    assertEquals(pinned, updated.isPinned)
                    assertEquals(firstClip.copiedMs, updated.copiedMs)
                }
                val removal = checkNotNull(PendingDeletes.schedule(firstClip.id, localOnly = false))
                withTimeout(10_000) {
                    while (UniSyncBridge.searchItems().any { it.id == firstClip.id }) delay(50)
                    PendingDeletes.undo(firstClip.id, removal)
                    while (UniSyncBridge.searchItems().none { it.id == firstClip.id }) delay(50)
                }
                val history = UniSyncBridge.searchItems()
                assertEquals(listOf(complete.id, firstClip.id), history.map { it.id })
                assertTrue(firstClip.copiedMs > 0)
                assertEquals(firstClip.copiedMs, history.single { it.id == firstClip.id }.copiedMs)
                assertEquals(firstClip.id, history.last().id)
                assertEquals("Earlier", buildSections(history, System.currentTimeMillis() + 172_800_000L).single().title)
                listOf(complete, history.last())
            } finally {
                watcher.cancelAndJoin()
            }
            if (hostPort != null) sendToTestHost(originals, digest(scroll) + digest(first), hostPort, lan)
        } finally {
            UniSyncBridge.stop()
            ImageThumbnailCache.clear()
            materialized.forEach { File(context.cacheDir, "clipboard-items/$it").deleteRecursively() }
            SendStageManager.rootDir(context).listFiles()?.filterNot { it in previousStages }?.forEach { it.deleteRecursively() }
            check(dir.deleteRecursively()) { "Could not remove the temporary test profile" }
        }
    }

    // Pairing codes stay on the emulator's host alias or a temporary adb reverse
    // mapping to the Mac's loopback socket. Only paired QUIC traffic uses the LAN.
    private suspend fun sendToTestHost(clips: List<PasteItem>, hashes: ByteArray, port: Int, lan: String?) {
        val host = lan ?: "10.0.2.2"
        Socket(if (lan == null) host else "127.0.0.1", port).use { socket ->
            socket.soTimeout = 90_000
            socket.getOutputStream().write(hashes)
            val reader = socket.getInputStream().bufferedReader()
            fun pair(): String {
                val (quic, code) = checkNotNull(reader.readLine()).split(' ')
                val paired = UniSyncBridge.pairWithPin("$host:$quic", code)
                check(paired.optBoolean("ok")) { "Could not pair Android with the local fixture" }
                return paired.getJSONObject("data").getString("peer_id")
            }
            // Pair directly with both temporary profiles so both devices are online.
            val unselected = pair()
            val selected = pair()
            check(unselected != selected)
            sendSelections(clips, selected, unselected)
            socket.getOutputStream().write(1) // Keep the receiver online through all three receipts.
        }
    }

    private suspend fun sendSelections(clips: List<PasteItem>, selected: String, unselected: String) {
        val repository = ShareSheetRepository()
        val completed = mutableSetOf<String>()
        // Repeat one send, then select both the scrolling image and the restored image.
        listOf(clips.take(1), clips.take(1), clips).forEachIndexed { index, selection ->
            val batch = ShareBatch(selection.map { ShareCaptureDetails(it, null) })
            val mac = withTimeout(45_000) {
                fun online(): List<PeerInfo> = UniSyncBridge.getStatus()?.peers.orEmpty()
                    .filter { !it.isSelf && it.connected }
                var peers = online()
                while (peers.map { it.deviceId }.toSet() != setOf(selected, unselected)) {
                    delay(200)
                    peers = online()
                }
                peers.single { it.deviceId == selected }
            }
            val result = repository.sendCircle(context, batch, listOf(mac), "")
            assertTrue(result.message, result.fullyConfirmed)
            assertEquals(result.message, setOf(selected), result.offeredFilePeers)
            fun currentOffer(): FileTransfer? {
                val fresh = UniSyncBridge.listTransfers().filterNot { it.transferId in completed }
                if (fresh.isEmpty()) return null
                check(fresh.size == 1) {
                    "Offer ${index + 1} created ${fresh.size} transfers: " +
                        fresh.joinToString { "${it.transferId} to ${it.peerDeviceId} (${it.status})" }
                }
                val offer = fresh.single()
                assertEquals("Unexpected direction for offer ${index + 1}", "outgoing", offer.direction)
                assertEquals("Unexpected recipient for offer ${index + 1}", selected, offer.peerDeviceId)
                // An interrupted, accepted send may still recover from its staged source.
                check(offer.status != "cancelled" && offer.status != "declined" &&
                    (offer.status != "failed" || offer.needsSources)
                ) {
                    "Offer ${index + 1} ${offer.status} at ${offer.transferredBytes}/${offer.totalBytes} bytes: ${offer.error}"
                }
                return offer
            }
            val receipt = withTimeoutOrNull(90_000) {
                var current = currentOffer()
                while (current?.status != "completed") {
                    delay(200)
                    current = currentOffer()
                }
                current
            } ?: run {
                val peer = UniSyncBridge.getStatus()?.peers?.find { it.deviceId == selected }
                val state = currentOffer()
                error(
                    "Offer ${index + 1} timed out. ${state?.status}, " +
                        "${state?.transferredBytes}/${state?.totalBytes} bytes, " +
                        "${state?.completedFiles}/${state?.totalFiles} files, error=${state?.error}, " +
                        "connected=${peer?.connected}, last error=${peer?.lastError}"
                )
            }
            assertTrue(completed.add(receipt.transferId))
            assertEquals(selection.size, receipt.totalFiles)
            assertEquals(receipt.totalFiles, receipt.completedFiles)
            assertEquals(selection.sumOf { it.totalSizeBytes }, receipt.totalBytes)
            assertEquals(receipt.totalBytes, receipt.transferredBytes)
            val receipts = UniSyncBridge.listTransfers()
            assertEquals(index + 1, receipts.size)
            assertEquals(completed, receipts.filter { it.status == "completed" }.map { it.transferId }.toSet())
            SendStageManager.refreshTransfers(context)
            check(!SendStageManager.hasActiveStaging())
        }
    }
}
