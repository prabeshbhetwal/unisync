package org.unisync.android

import android.content.Context
import android.net.Uri
import kotlinx.coroutines.runBlocking
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config
import org.unisync.android.clipboard.SendStageManager
import org.unisync.android.clipboard.offerToRecipients
import org.unisync.android.clipboard.toggleRecipient
import org.unisync.android.nativebridge.FileTransfer
import org.unisync.android.nativebridge.PeerInfo
import java.io.File
import java.util.Collections
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class SendBatchTest {
    private val context: Context get() = RuntimeEnvironment.getApplication()
    private val laptop = PeerInfo("a", "Laptop", "macos", false, true, null)
    private val pc = PeerInfo("b", "PC", "windows", false, true, null)

    private fun stage() = SendStageManager.stageUris(
        context,
        listOf("one", "two").map { name ->
            Uri.fromFile(File(context.filesDir, name).apply { writeText(name) })
        }
    ).also { assertEquals(2, it.stagedPaths.size) }

    private fun transfer(id: String, status: String) = FileTransfer(
        transferId = id, direction = "outgoing", peerDeviceId = id, peerDeviceName = id,
        totalFiles = 2, completedFiles = 0, totalBytes = 6, transferredBytes = 0,
        bytesPerSec = 0, status = status, currentFile = null, note = null,
        error = null, savedPaths = emptyList()
    )

    private fun accepted(id: String) =
        JSONObject().put("ok", true).put("data", JSONObject().put("transfer_id", id))

    @Test
    fun togglingDoesNotReplaceOtherDevicesOrMutateOpenPickerTargets() {
        val picker = emptyList<String>().toggleRecipient("a").toggleRecipient("b")
        val remaining = picker.toggleRecipient("a")
        assertEquals(listOf("a", "b"), picker)
        assertEquals(listOf("b"), remaining)
        assertTrue(remaining.toggleRecipient("b").isEmpty())
    }

    @Test
    fun bothDevicesUseOneCopyUntilTheLastTransferFinishes() = runBlocking {
        val batch = stage()
        val sent = Collections.synchronizedList(mutableListOf<Triple<String, List<String>, String?>>())
        val inFlight = CountDownLatch(2)
        val result = batch.offerToRecipients(listOf("a", "b", "a"), listOf(laptop, pc), "  hello ") { id, paths, note ->
            sent.add(Triple(id, paths, note))
            inFlight.countDown()
            check(inFlight.await(5, TimeUnit.SECONDS))
            // A fast recipient may complete before the next offer returns.
            SendStageManager.cleanupCompletedTransfers(context, listOf(transfer("a", "completed")))
            accepted(id)
        }
        assertEquals(2, result.started)
        assertEquals(listOf("a", "b").map { Triple(it, batch.stagedPaths, "hello") }, sent.sortedBy { it.first })
        SendStageManager.cleanupCompletedTransfers(context, emptyList())
        SendStageManager.cleanupCompletedTransfers(context, listOf(transfer("a", "completed")))
        SendStageManager.cleanupCompletedTransfers(context, listOf(transfer("b", "transferring")))
        assertEquals(listOf("one", "two"), batch.stagedPaths.map { File(it).readText() })
        val interrupted = transfer("b", "failed").copy(needsSources = true)
        SendStageManager.cleanupCompletedTransfers(context, listOf(interrupted))
        assertTrue(batch.stageDir.exists())
        SendStageManager.cleanupCompletedTransfers(context, listOf(transfer("b", "cancelled")))
        assertFalse(batch.stageDir.exists())
    }

    @Test
    fun revalidatesPickerTargetsAndContinuesAfterAFailedOffer() = runBlocking {
        val batch = stage()
        val attempted = Collections.synchronizedList(mutableListOf<String>())
        val peers = listOf(pc.copy(connected = false), laptop, pc.copy(deviceId = "self", isSelf = true))
        val result = batch.offerToRecipients(listOf("b", "self", "removed", "a"), peers, "") { id, _, _ ->
            attempted.add(id)
            if (id == "a") return@offerToRecipients JSONObject().put("ok", false)
            accepted(id)
        }
        assertEquals(listOf("a", "b"), attempted.sorted())
        assertEquals(1, result.started)
        assertEquals(setOf("a", "removed", "self"), result.failed.toSet())
        assertTrue(batch.stageDir.exists())
        SendStageManager.cleanupCompletedTransfers(context, listOf(transfer("b", "failed")))
        assertFalse(batch.stageDir.exists())
    }

    @Test
    fun rejectedOffersDiscardStagedFilesWithoutSelectingAReplacement() = runBlocking {
        val batch = stage()
        val attempted = Collections.synchronizedList(mutableListOf<String>())
        val result = batch.offerToRecipients(listOf("removed", "b"), listOf(laptop, pc), "") { id, _, _ ->
            attempted.add(id)
            JSONObject().put("ok", false)
        }
        assertEquals(listOf("b"), attempted)
        assertEquals(0, result.started)
        assertEquals(setOf("removed", "b"), result.failed.toSet())
        assertFalse(batch.stageDir.exists())
    }

    @Test
    fun confirmedClearReleasesOnlyRetiredOwnersEvenBeforeTheFirstSnapshot() = runBlocking {
        val batch = stage()
        batch.offerToRecipients(listOf("a", "b"), listOf(laptop, pc), "") { id, _, _ -> accepted(id) }
        SendStageManager.releaseCleared(setOf("a"))
        assertTrue(batch.stageDir.exists())
        SendStageManager.cleanupCompletedTransfers(context, listOf(transfer("b", "failed").copy(needsSources = true)))
        assertTrue(batch.stageDir.exists())
        assertFalse(SendStageManager.isPreparingSend())
        SendStageManager.releaseCleared(setOf("b"))
        assertFalse(batch.stageDir.exists())
        assertFalse(SendStageManager.hasActiveStaging())
    }

    @Test
    fun aClearDuringTheOfferIsRememberedUntilTheBatchBindsItsTransferId() = runBlocking {
        val batch = stage()
        batch.offerToRecipients(listOf("a"), listOf(laptop), "") { id, _, _ ->
            assertTrue(SendStageManager.isPreparingSend())
            SendStageManager.releaseCleared(setOf(id))
            assertTrue(batch.stageDir.exists())
            accepted(id)
        }
        assertFalse(batch.stageDir.exists())
        assertFalse(SendStageManager.hasActiveStaging())
    }

    @Test
    fun aMissingOwnerIsReleasedOnlyAfterConfirmedRevocation() = runBlocking {
        val batch = stage()
        batch.offerToRecipients(listOf("a"), listOf(laptop), "") { _, _, _ -> accepted("one") }
        SendStageManager.cleanupCompletedTransfers(context, emptyList()) { setOf("a") }
        assertTrue(batch.stageDir.exists())
        SendStageManager.cleanupCompletedTransfers(context, emptyList()) { null }
        assertTrue(batch.stageDir.exists())
        SendStageManager.cleanupCompletedTransfers(context, emptyList()) { setOf("b") }
        assertFalse(batch.stageDir.exists())
    }

    @Test
    fun nativeInterruptionDoesNotDeleteSourcesOrPreselectADuplicateRetry() = runBlocking {
        val batch = stage()
        val result = batch.offerToRecipients(listOf("a"), listOf(laptop), "") { _, _, _ ->
            JSONObject().put("ok", false).put("unconfirmed", true)
                .put("attempt_id", "40000000-0000-7000-8000-000000000001")
        }
        assertEquals(1, result.unconfirmed)
        assertEquals(setOf("a"), result.unconfirmedPeers)
        assertTrue(result.startedPeers.isEmpty())
        assertTrue(result.failed.isEmpty())
        assertTrue(batch.stageDir.exists())
        SendStageManager.cleanupCompletedTransfers(context, listOf(transfer("recovered", "offered")))
        assertTrue(batch.stageDir.exists())
        SendStageManager.cleanupCompletedTransfers(context, listOf(transfer("recovered", "cancelled")))
        assertFalse(batch.stageDir.exists())
    }

    @Test
    fun interruptedBridgeKeepsUnidentifiedOfferAfterKnownPeerCompletes() = runBlocking {
        val batch = stage()
        val result = batch.offerToRecipients(listOf("a", "b"), listOf(laptop, pc), "") { id, _, _ ->
            if (id == "a") error("interrupted after persisting the offer")
            accepted(id)
        }
        assertEquals(1, result.started)
        assertEquals(1, result.unconfirmed)
        assertEquals(setOf("b"), result.startedPeers)
        assertEquals(setOf("a"), result.unconfirmedPeers)
        assertTrue(result.failed.isEmpty())
        SendStageManager.cleanupCompletedTransfers(
            context, listOf(transfer("b", "completed"), transfer("recovered", "offered"))
        )
        assertTrue(batch.stageDir.exists())
        SendStageManager.cleanupCompletedTransfers(context, listOf(transfer("recovered", "completed")))
        assertFalse(batch.stageDir.exists())
    }

    @Test
    fun missingBridgeIdIsNotReportedAsSuccessAndCleanupWaitsForIdle() = runBlocking {
        val batch = stage()
        val result = batch.offerToRecipients(listOf("a"), listOf(laptop), "") { _, _, _ ->
            JSONObject().put("ok", true)
        }
        assertEquals(0, result.started)
        assertEquals(1, result.unconfirmed)
        SendStageManager.cleanupCompletedTransfers(context, listOf(transfer("a", "offered")))
        assertTrue(batch.stageDir.exists())
        SendStageManager.cleanupCompletedTransfers(context, listOf(transfer("a", "declined")))
        assertFalse(batch.stageDir.exists())
    }
}
