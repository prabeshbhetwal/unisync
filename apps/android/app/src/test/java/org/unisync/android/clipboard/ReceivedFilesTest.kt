package org.unisync.android.clipboard

import android.app.Notification
import android.content.ContentProvider
import android.content.ContentValues
import android.content.Context
import android.database.MatrixCursor
import android.net.Uri
import android.os.ParcelFileDescriptor
import android.provider.OpenableColumns
import androidx.test.core.app.ApplicationProvider
import kotlinx.coroutines.runBlocking
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.shadows.ShadowContentResolver
import org.unisync.android.nativebridge.FileTransfer
import org.unisync.android.service.TransferNotifications
import java.io.File

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class ReceivedFilesTest {
    @get:Rule
    val downloads = TemporaryFolder()

    private val context: Context = ApplicationProvider.getApplicationContext()

    private fun transfer(
        id: String,
        status: String = "completed",
        direction: String = "incoming",
        paths: List<String> = emptyList()
    ) = FileTransfer(
        id, direction, "peer", "Office PC", maxOf(1, paths.size), 0, 1, 1, 0, status, null, null, null, paths
    )

    /** Stands in for the system's Downloads provider: files are reached by content URI only. */
    private fun downloadsUri(file: File): Uri {
        ShadowContentResolver.registerProviderInternal("downloads.test", DownloadsProvider())
        return Uri.Builder().scheme("content").authority("downloads.test").appendPath(file.path).build()
    }

    private class DownloadsProvider : ContentProvider() {
        private fun file(uri: Uri) = File(requireNotNull(uri.lastPathSegment))
        override fun onCreate() = true
        override fun openFile(uri: Uri, mode: String): ParcelFileDescriptor =
            ParcelFileDescriptor.open(file(uri), ParcelFileDescriptor.parseMode(mode))
        override fun query(
            uri: Uri, projection: Array<out String>?, selection: String?,
            selectionArgs: Array<out String>?, sortOrder: String?
        ) = MatrixCursor(arrayOf(OpenableColumns.DISPLAY_NAME)).apply { addRow(arrayOf(file(uri).name)) }
        override fun getType(uri: Uri): String? = null
        override fun insert(uri: Uri, values: ContentValues?): Uri? = null
        override fun update(uri: Uri, values: ContentValues?, selection: String?, selectionArgs: Array<out String>?) = 0
        override fun delete(uri: Uri, selection: String?, selectionArgs: Array<out String>?) = 0
    }

    private fun received(name: String, text: String) =
        receivedFilesDirectory(context).resolve(name).apply { parentFile?.mkdirs(); writeText(text) }

    @Test
    fun onlyTransfersThatEndAfterTheFirstLookAreAnnouncedAndOnlyOnce() {
        val old = transfer("old")
        assertTrue(ReceivedFiles.unsettled(context, listOf(old)).isEmpty())

        val new = transfer("new", status = "failed")
        val all = listOf(old, new, transfer("out", direction = "outgoing"), transfer("run", status = "transferring"))
        assertEquals(listOf(new), ReceivedFiles.unsettled(context, all))
        ReceivedFiles.settle(context, new)
        assertTrue(ReceivedFiles.unsettled(context, all).isEmpty())

        // A failed transfer that is resumed and completes is news again.
        assertEquals(listOf("new"), ReceivedFiles.unsettled(context, listOf(transfer("new"))).map { it.transferId })
    }

    @Test
    fun movedFilesAreFoundAgainEvenWhenALaterTransferReusesTheirName() {
        val save = { file: File, folder: String ->
            downloads.root.resolve(folder).apply { mkdirs() }
                .let { File.createTempFile(file.nameWithoutExtension, ".${file.extension}", it) }
                .also { file.copyTo(it, overwrite = true) }.path
        }
        val first = transfer("a", paths = listOf(received("trip/plan.txt", "first").path))
        assertTrue(ReceivedFiles.moveToDownloads(context, first, save))
        assertFalse(File(first.savedPaths[0]).exists())
        val second = transfer("b", paths = listOf(received("trip/plan.txt", "second").path))
        assertTrue(ReceivedFiles.moveToDownloads(context, second, save))

        val moved = File(ReceivedFiles.locate(context, "a", first.savedPaths[0]))
        assertEquals("first", moved.readText())
        assertEquals("trip", moved.parentFile?.name)
        assertEquals("second", File(ReceivedFiles.locate(context, "b", second.savedPaths[0])).readText())
    }

    @Test
    fun aFileThatCannotBeMovedStaysAvailableInsideUniSync() {
        val file = received("photo.jpg", "x")
        val transfer = transfer("a", paths = listOf(file.path))
        assertFalse(ReceivedFiles.moveToDownloads(context, transfer) { _, _ -> error("no space") })
        assertTrue(file.exists())
        assertEquals(file.path, ReceivedFiles.locate(context, "a", file.path))

        val notification = TransferNotifications.received(context, transfer, inDownloads = false)
        assertEquals("Received photo.jpg from Office PC", notification.extras.getString(Notification.EXTRA_TITLE))
        assertEquals(listOf("Open", "Share"), notification.actions.map { it.title.toString() })
        assertEquals("File received", notification.publicVersion.extras.getString(Notification.EXTRA_TITLE))
    }

    @Test
    fun aMovedFileIsReadThroughItsContentUriAndNotItsPath() = runBlocking {
        val published = received("published/plan.txt", "the plan")
        val uri = downloadsUri(published)
        val original = received("plan.txt", "the plan")
        val transfer = transfer("a", paths = listOf(original.path))
        assertTrue(ReceivedFiles.moveToDownloads(context, transfer) { _, _ -> uri.toString() })
        assertFalse(original.exists())

        val file = receivedAttachment(context, ReceivedFiles.locate(context, "a", original.path))
        assertEquals("plan.txt", file.file.name)
        assertEquals("text/plain", file.mimeType)
        assertEquals(uri, file.uri(context))
        val copy = received("copy.txt", "")
        assertTrue(context.saveAttachment(file.source, downloadsUri(copy)))
        assertEquals("the plan", copy.readText())

        assertTrue(published.delete())
        assertTrue(runCatching { receivedAttachment(context, uri.toString()) }.isFailure)
    }

    @Test
    fun aSingleOfferCanBeAnsweredFromItsNotification() {
        val one = TransferNotifications.offer(context, listOf(transfer("a", status = "offered")))
        assertEquals(listOf("Accept", "Decline"), one.actions.map { it.title.toString() })
        val two = TransferNotifications.offer(context, listOf(transfer("a"), transfer("b")))
        assertTrue(two.actions.isNullOrEmpty())
    }
}
