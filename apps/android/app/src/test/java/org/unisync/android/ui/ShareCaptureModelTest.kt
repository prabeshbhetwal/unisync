package org.unisync.android.ui

import android.content.ClipData
import android.content.Context
import android.content.Intent
import android.net.Uri
import android.os.Looper
import androidx.test.core.app.ApplicationProvider
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.async
import kotlinx.coroutines.launch
import kotlinx.coroutines.CoroutineScope
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import org.unisync.android.clipboard.CaptureOutcome
import org.unisync.android.clipboard.CapturePayload
import org.unisync.android.clipboard.CaptureResult
import org.unisync.android.clipboard.SendStageManager
import org.unisync.android.clipboard.ShareBatch
import org.unisync.android.clipboard.ShareCaptureDetails
import org.unisync.android.clipboard.notEnoughSpace
import org.unisync.android.nativebridge.PeerInfo
import org.unisync.android.testClip
import org.unisync.android.ui.state.stage
import org.unisync.android.ui.state.storedForCircle
import java.io.File

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class ShareCaptureModelTest {
    private val context: Context = ApplicationProvider.getApplicationContext()
    private val captured = mutableListOf<CapturePayload>()
    private var result = CaptureResult.CAPTURED

    private val model = ShareCaptureModel(start = { true }) { _, payload ->
        captured += payload
        CaptureOutcome(
            result,
            ShareBatch(listOf(ShareCaptureDetails(testClip("hello"), "ticket"))).takeIf { result == CaptureResult.CAPTURED }
        )
    }

    private fun settle(done: () -> Boolean) {
        repeat(200) {
            shadowOf(Looper.getMainLooper()).idle()
            if (done()) return
            Thread.sleep(10)
        }
        error("Timed out")
    }

    private fun open(intent: Intent) {
        model.submit(context, intent)
        settle { model.outcome.value != null }
    }

    private fun save(teamOnly: Boolean = false): Result<ShareBatch?> {
        val out = CompletableDeferred<Result<ShareBatch?>>()
        CoroutineScope(Dispatchers.Main).launch {
            out.complete(runCatching { checkNotNull(model.outcome.value?.pending).save(teamOnly) })
        }
        settle { out.isCompleted }
        @OptIn(kotlinx.coroutines.ExperimentalCoroutinesApi::class)
        return out.getCompleted()
    }

    private val text = Intent(Intent.ACTION_SEND).setType("text/plain").putExtra(Intent.EXTRA_TEXT, "hello")

    @Test
    fun theDraftAndItsResultOutliveTheScreen() {
        open(Intent(Intent.ACTION_SEND).setType("text/plain").putExtra(Intent.EXTRA_TEXT, "hello"))
        val draft = checkNotNull(model.draft)
        draft.state.sendAfterReview = true
        save()
        assertTrue(checkNotNull(model.draft).state.sendAfterReview)
        assertNull(model.finished.value)
        draft.onDone("Sent to 1 team")
        assertEquals("Sent to 1 team", model.finished.value)
    }

    @Test
    fun nothingIsStoredUntilTheUserChoosesADestination() {
        open(text)
        assertNotNull(model.outcome.value?.pending)
        assertTrue(captured.isEmpty())
        assertNull(model.saved.value)

        assertTrue(save().isSuccess)
        assertTrue(save().isSuccess)
        assertEquals("a second destination reuses the stored clip", 1, captured.size)
        assertNotNull(model.saved.value)
    }

    @Test
    fun textForSomeDevicesIsStagedAsAFileAndNeverStored() {
        open(text)
        val pending = checkNotNull(model.outcome.value?.pending)
        val peers = listOf("self", "laptop", "tablet").map {
            PeerInfo(it, it, "linux", isSelf = it == "self", connected = true, transportTier = null)
        }
        assertFalse(pending.storedForCircle(peers.filter { it.deviceId == "laptop" }, peers))
        assertTrue(pending.storedForCircle(peers.filterNot { it.isSelf }, peers))

        val stage = pending.stage(context)
        assertEquals(listOf("hello"), stage.stagedPaths.map { File(it).readText() })
        assertTrue(captured.isEmpty())
        SendStageManager.bindOrDiscard(stage.stageDir, emptyMap())
        assertFalse(stage.stageDir.exists())
    }

    @Test
    fun preparingATeamShareKeepsTheCaptureOnThisPhone() {
        open(text)
        val staged = checkNotNull(save(teamOnly = true).getOrThrow())
        assertTrue(staged.teamOnly)
        assertTrue(captured.single().teamOnly)
        assertTrue(model.saved.value?.teamOnly == true)
    }

    @Test
    fun aFailedSaveCanBeRepeated() {
        open(text)
        result = CaptureResult.FAILED
        assertEquals(CaptureResult.FAILED.message, save().exceptionOrNull()?.message)
        result = CaptureResult.CAPTURED
        assertTrue(save().isSuccess)
    }

    @Test
    fun textSharedWithAFileBecomesItsCaption() {
        val photo = Uri.parse("content://gallery/1")
        open(
            Intent(Intent.ACTION_SEND).setType("image/jpeg").putExtra(Intent.EXTRA_TEXT, "At the beach")
                .putExtra(Intent.EXTRA_STREAM, photo).apply { clipData = ClipData.newRawUri("photo", photo) }
        )
        val pending = checkNotNull(model.outcome.value?.pending)
        assertEquals(listOf(photo), pending.attachments)
        assertEquals("At the beach", pending.caption)
    }

    @Test
    fun aFullPhoneIsReportedWithTheSpaceNeeded() {
        val message = notEnoughSpace(context, emptyList(), freeBytes = 1L shl 30, needed = 1L shl 30)
        assertEquals("Not enough space on this phone (needs 1.0 GB)", message)
        assertNull(notEnoughSpace(context, emptyList(), freeBytes = 1L shl 31, needed = 1L shl 30))
        // A provider that doesn't report a size must not block the share.
        assertNull(notEnoughSpace(context, listOf(Uri.parse("content://gallery/1")), freeBytes = 0L))
    }
}
