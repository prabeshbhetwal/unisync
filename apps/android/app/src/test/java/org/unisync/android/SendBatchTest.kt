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
import org.robolectric.shadows.ShadowSystemClock
import org.unisync.android.clipboard.SendStageManager
import org.unisync.android.clipboard.offerToRecipients
import org.unisync.android.clipboard.toggleRecipient
import org.unisync.android.nativebridge.FileTransfer
import org.unisync.android.nativebridge.PeerInfo
import java.io.File
import java.time.Duration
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
            testFileOffer(id)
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
            testFileOffer(id)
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
        batch.offerToRecipients(listOf("a", "b"), listOf(laptop, pc), "") { id, _, _ -> testFileOffer(id) }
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
            testFileOffer(id)
        }
        assertFalse(batch.stageDir.exists())
        assertFalse(SendStageManager.hasActiveStaging())
    }

    @Test
    fun aMissingOwnerIsReleasedOnlyAfterConfirmedRevocation() = runBlocking {
        val batch = stage()
        batch.offerToRecipients(listOf("a"), listOf(laptop), "") { id, _, _ -> testFileOffer(id, "one") }
        SendStageManager.cleanupCompletedTransfers(context, emptyList()) { setOf("a") }
        assertTrue(batch.stageDir.exists())
        SendStageManager.cleanupCompletedTransfers(context, emptyList()) { null }
        assertTrue(batch.stageDir.exists())
        SendStageManager.cleanupCompletedTransfers(context, emptyList()) { setOf("b") }
        assertTrue(batch.stageDir.exists())
        ShadowSystemClock.advanceBy(Duration.ofMinutes(4))
        SendStageManager.cleanupCompletedTransfers(context, emptyList()) { setOf("a") }
        ShadowSystemClock.advanceBy(Duration.ofMinutes(2))
        SendStageManager.cleanupCompletedTransfers(context, emptyList()) { setOf("b") }
        assertTrue(batch.stageDir.exists())
        ShadowSystemClock.advanceBy(Duration.ofMinutes(6))
        SendStageManager.cleanupCompletedTransfers(context, listOf(transfer("b", "offered"))) { setOf("b") }
        assertTrue(batch.stageDir.exists())
        SendStageManager.cleanupCompletedTransfers(context, emptyList()) { setOf("b") }
        assertFalse(batch.stageDir.exists())
    }

    @Test
    fun nativeInterruptionDoesNotDeleteSourcesOrPreselectADuplicateRetry() = runBlocking {
        val batch = stage()
        val attempt = "40000000-0000-7000-8000-000000000001"
        val result = batch.offerToRecipients(listOf("a"), listOf(laptop), "") { _, _, _ ->
            JSONObject().put("ok", false).put("unconfirmed", true).put("attempt_id", attempt)
        }
        assertEquals(1, result.unconfirmed)
        assertEquals(setOf("a"), result.unconfirmedPeers)
        assertTrue(result.startedPeers.isEmpty())
        assertTrue(result.failed.isEmpty())
        assertTrue(batch.stageDir.exists())
        SendStageManager.cleanupCompletedTransfers(context, emptyList()) { emptySet() }
        assertTrue(batch.stageDir.exists())
        val recovered = transfer(attempt, "offered").copy(peerDeviceId = "a")
        SendStageManager.cleanupCompletedTransfers(context, listOf(recovered))
        ShadowSystemClock.advanceBy(Duration.ofMinutes(6))
        SendStageManager.cleanupCompletedTransfers(context, emptyList()) { emptySet() }
        assertTrue(batch.stageDir.exists())
        SendStageManager.cleanupCompletedTransfers(context, listOf(
            recovered.copy(status = "cancelled"), recovered.copy(direction = "incoming"),
            recovered.copy(peerDeviceId = "other")
        ))
        assertFalse(batch.stageDir.exists())
    }

    @Test
    fun interruptedAttemptThatNeverReachedNativeStorageExpiresOnlyWhenIdle() = runBlocking {
        val batch = stage()
        batch.offerToRecipients(listOf("a"), listOf(laptop), "") { _, _, _ ->
            JSONObject().put("ok", false).put("unconfirmed", true)
                .put("attempt_id", "40000000-0000-7000-8000-000000000001")
        }
        ShadowSystemClock.advanceBy(Duration.ofMinutes(6))
        SendStageManager.cleanupCompletedTransfers(context, listOf(transfer("b", "offered")))
        assertTrue(batch.stageDir.exists())
        SendStageManager.cleanupCompletedTransfers(context, emptyList())
        assertFalse(batch.stageDir.exists())
    }

    @Test
    fun interruptedBridgeKeepsUnidentifiedOfferAfterKnownPeerCompletes() = runBlocking {
        val batch = stage()
        val result = batch.offerToRecipients(listOf("a", "b"), listOf(laptop, pc), "") { id, _, _ ->
            if (id == "a") error("interrupted after persisting the offer")
            testFileOffer(id)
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
    fun malformedIncomingAndAmbiguousRepliesWaitForTransfersWithoutRetrying() = runBlocking {
        val replies = listOf(
            testFileOffer("b"),
            testFileOffer("a", direction = "incoming"),
            testFileOffer("a", status = "unknown"),
            testFileOffer("a", "null"),
            testFileOffer("a", "  "),
            testFileOffer("a").also { it.getJSONObject("data").remove("status") },
            testFileOffer("a").also { it.getJSONObject("data").remove("peer_device_id") },
            testFileOffer("a").also { it.getJSONObject("data").remove("direction") },
            testFileOffer("a").also { it.getJSONObject("data").put("transfer_id", 42) },
            testFileOffer("a").put("ok", false),
            testFileOffer("a").put("unconfirmed", true).put("attempt_id", "40000000-0000-7000-8000-000000000001"),
            JSONObject().put("ok", false).put("attempt_id", "unknown")
        )
        for (reply in replies) {
            val batch = stage()
            val result = batch.offerToRecipients(listOf("a"), listOf(laptop), "") { _, _, _ -> reply }
            assertEquals(reply.toString(), setOf("a"), result.unconfirmedPeers)
            assertTrue(result.startedPeers.isEmpty())
            assertTrue(result.failed.isEmpty())
            assertTrue(batch.stageDir.exists())
            SendStageManager.cleanupCompletedTransfers(context, emptyList())
            assertFalse(batch.stageDir.exists())
        }
    }

    @Test
    fun repeatedTransferIdsCannotConfirmEitherPeer() = runBlocking {
        val batch = stage()
        val result = batch.offerToRecipients(listOf("a", "b"), listOf(laptop, pc), "") { id, _, _ ->
            val receipt = "40000000-0000-7000-8000-abcdef123456"
            testFileOffer(id, if (id == "a") receipt.uppercase() else receipt)
        }
        assertEquals(setOf("a", "b"), result.unconfirmedPeers)
        assertTrue(result.startedPeers.isEmpty())
        assertTrue(result.failed.isEmpty())
        SendStageManager.cleanupCompletedTransfers(context, emptyList())
        assertFalse(batch.stageDir.exists())
    }

    @Test
    fun matchingTerminalRepliesReleaseSourcesAndOnlyCompletedReportsSuccess() = runBlocking {
        for (status in listOf("completed", "failed", "declined", "cancelled")) {
            val batch = stage()
            val result = batch.offerToRecipients(listOf("a"), listOf(laptop), "") { id, _, _ ->
                testFileOffer(id, status = status)
            }
            assertEquals(status, status == "completed", "a" in result.startedPeers)
            assertEquals(status, status != "completed", "a" in result.failed)
            assertTrue(result.unconfirmedPeers.isEmpty())
            assertFalse(batch.stageDir.exists())
        }
    }

    @Test
    fun interruptedTransferKeepsItsSourcesUntilItsOwnOutgoingReceiptArrives() = runBlocking {
        val batch = stage()
        val result = batch.offerToRecipients(listOf("a"), listOf(laptop), "") { id, _, _ ->
            testFileOffer(id, status = "failed").also { it.getJSONObject("data").put("needs_sources", true) }
        }
        assertTrue(result.failed.isEmpty())
        assertEquals(setOf("a"), result.unconfirmedPeers)
        val done = transfer("a", "completed")
        for (snapshot in listOf(emptyList(), listOf(done.copy(direction = "incoming")), listOf(done.copy(peerDeviceId = "b")))) {
            SendStageManager.cleanupCompletedTransfers(context, snapshot)
            assertTrue(batch.stageDir.exists())
        }
        SendStageManager.cleanupCompletedTransfers(context, listOf(done, transfer("b", "transferring")))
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
