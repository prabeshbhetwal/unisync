package org.unisync.android.ui

import android.content.Context
import android.net.Uri
import android.os.Looper
import androidx.lifecycle.ViewModel
import androidx.lifecycle.ViewModelProvider
import androidx.lifecycle.ViewModelStore
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Job
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withContext
import org.json.JSONObject
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertSame
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import org.unisync.android.clipboard.SendStageManager
import org.unisync.android.clipboard.ShareBatch
import org.unisync.android.clipboard.ShareCaptureDetails
import org.unisync.android.nativebridge.PasteItem
import org.unisync.android.nativebridge.PeerInfo
import org.unisync.android.nativebridge.UniSyncBridge
import org.unisync.android.testClip
import org.unisync.android.testFileOffer
import org.unisync.android.ui.screens.CircleShareProgress
import org.unisync.android.ui.screens.InAppShare
import org.unisync.android.ui.screens.ShareDraftState
import org.unisync.android.ui.screens.ShareFileTransport
import org.unisync.android.ui.screens.ShareSheetRepository
import org.unisync.android.ui.screens.WorkspaceTransport
import org.unisync.android.ui.state.DropTarget
import org.unisync.android.ui.state.DropTargetKind
import org.unisync.android.ui.state.PendingShare
import org.unisync.android.ui.state.storedForCircle
import java.io.File

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class DeviceImageShareTest {
    private val context: Context get() = RuntimeEnvironment.getApplication()
    private val mac = PeerInfo("mac", "Laptop", "macos", false, true, null)
    private val pc = PeerInfo("pc", "Desktop", "windows", false, true, null)
    private val local = testClip("", id = "local").copy(
        primaryType = "Image", fileName = "Screenshot.jpg", gatedPeerIds = listOf("mac", "pc")
    )
    private val synced = local.copy(id = "synced", gatedPeerIds = emptyList(), ackedPeerIds = listOf("mac"))
    private val sendLock = Any()
    private val sent = mutableListOf<Pair<String, List<File>>>()
    private val history = mutableListOf<String>()
    private val notes = mutableListOf<String?>()
    private val sources = mutableListOf<List<String>>()
    private var peers = listOf(mac, pc)
    private var unavailable: String? = null
    private var hidden: String? = null
    private var cancelWhenCheckingPeers: Job? = null
    private var acknowledgeText = true
    private var textAckRule: ((itemId: String, deviceId: String) -> Boolean)? = null
    private var sendResponseRule: ((deviceId: String) -> JSONObject)? = null
    private val repository = ShareSheetRepository(
        WorkspaceTransport { op, args ->
            check(op == "workspace.sync")
            val itemId = args.getString("item_id")
            val deviceId = args.getString("device_id")
            history.add("$itemId/$deviceId")
            val ack = textAckRule?.invoke(itemId, deviceId) ?: acknowledgeText
            JSONObject().put("acknowledged", ack)
        },
        ShareFileTransport(
            paired = { cancelWhenCheckingPeers?.cancel(); peers },
            originals = { ctx, clip ->
                check(clip.id != unavailable)
                val dir = File(ctx.filesDir, clip.id).apply { mkdirs() }
                listOf(Uri.fromFile(File(dir, "Screenshot.jpg").apply { writeText("original-${clip.id}") }))
            },
            visible = { it != hidden },
            send = { id, paths, note, itemIds ->
                synchronized(sendLock) {
                    sources.add(itemIds)
                    sent.add(id to paths.map(::File))
                    notes.add(note)
                }
                sendResponseRule?.invoke(id)
                    ?: testFileOffer(id, "offer-$id")
            },
            awaitEngine = { true }
        )
    )

    private fun batch(vararg clips: PasteItem) = ShareBatch(clips.map { ShareCaptureDetails(it, null) })

    @After
    fun cleanup() {
        SendStageManager.cleanupCompletedTransfers(context, emptyList()) { emptySet() }
    }

    @Test
    fun receiptForADifferentDeviceNeverConfirmsOrReoffersTheSelectedImage() = runBlocking {
        sendResponseRule = { testFileOffer(pc.deviceId, "other-device-offer") }
        val first = repository.sendCircle(context, batch(local), listOf(mac), "")
        assertFalse(first.fullyConfirmed)
        assertEquals(setOf("mac"), first.unconfirmedFilePeers)
        assertTrue(first.offeredFilePeers.isEmpty())
        assertTrue(first.retryPeerIds.isEmpty())
        val progress = CircleShareProgress().merge(first)
        val repeated = repository.sendCircle(context, batch(local), listOf(mac), "", progress)
        assertFalse(repeated.fullyConfirmed)
        assertTrue(repeated.message.contains("Check recent transfers"))
        assertEquals(listOf("mac"), sent.map { it.first })
    }

    @Test
    fun privateAndAlreadySyncedImagesAreOneDirectOfferToOnlyTheChosenPeer() = runBlocking {
        val result = repository.sendCircle(context, batch(local, synced), listOf(mac, mac), "  scroll  ")
        assertTrue(result.message.contains("Laptop"))
        assertTrue(history.isEmpty())
        assertEquals(listOf("mac"), sent.map { it.first })
        val staged = sent.single().second
        assertEquals(2, staged.distinct().size)
        assertEquals(listOf("original-local", "original-synced"), staged.map { it.readText() })
        assertEquals(listOf("scroll"), notes)
        assertEquals(listOf("local", "synced"), sources.single())
        assertTrue(staged.all { it.parentFile?.parentFile == SendStageManager.rootDir(context) })
    }

    @Test
    fun aSingleImageWithoutANoteDoesNotRequireAnExistingReplica() = runBlocking {
        repository.sendCircle(context, batch(local), listOf(mac), "")
        assertEquals("original-local", sent.single().second.single().readText())
        assertEquals(listOf<String?>(null), notes)
        assertTrue(history.isEmpty())
    }

    @Test
    fun onlyInAppOffersPassClipIdentitiesForRecipientChecks() {
        val paths = listOf("/stage/scan.png")
        assertEquals(org.json.JSONArray(paths).toString(), UniSyncBridge.transferSources(paths, emptyList()))
        val stored = JSONObject(UniSyncBridge.transferSources(paths, listOf("local")))
        assertEquals(paths.single(), stored.getJSONArray("paths").getString(0))
        assertEquals("local", stored.getJSONArray("item_ids").getString(0))
    }

    @Test
    fun mixedSelectionKeepsOnlyTextOnTheHistoryPath() = runBlocking {
        repository.sendCircle(context, batch(local, testClip("sample", id = "text")), listOf(mac), "")
        assertEquals(listOf("text/mac"), history)
        assertEquals(listOf("local"), sources.single())
        assertEquals("mac", sent.single().first)
        assertEquals("original-local", sent.single().second.single().readText())
    }

    @Test
    fun cancellationDuringStagingOrTheFinalPeerCheckDiscardsFilesBeforeAnOffer() = runBlocking {
        val file = File(context.filesDir, "long.png").apply { writeBytes(ByteArray(1024 * 1024)) }
        var checks = 0
        val copy = runCatching {
            SendStageManager.stageUris(context, listOf(Uri.fromFile(file))) {
                if (++checks == 3) throw CancellationException()
            }
        }
        assertTrue(copy.exceptionOrNull() is CancellationException)
        assertFalse(SendStageManager.hasActiveStaging())

        val job = Job()
        cancelWhenCheckingPeers = job
        val offer = runCatching {
            withContext(job) { repository.sendCircle(context, batch(local), listOf(mac), "") }
        }
        assertTrue(offer.exceptionOrNull() is CancellationException)
        assertTrue(sent.isEmpty())
        assertFalse(SendStageManager.hasActiveStaging())
        assertTrue(SendStageManager.rootDir(context).listFiles().isNullOrEmpty())
    }

    @Test
    fun failedSelectionCanRetryOnceAndOnlyMissingTextRemainsAfterAnOffer() {
        val share = InAppShare(repository)
        val text = testClip("example", id = "text")
        val clips = listOf(local, text)
        val target = DropTarget(DropTargetKind.DEVICE, "Laptop", deviceId = "mac")
        share.selection.selectAll(clips.map { it.id })
        fun send(items: List<PasteItem>) {
            share.messageShown()
            share.selection.requestSendToDevice(target)
            share.sendSelection(context, items, mac)
            share.sendSelection(context, items, mac)
            repeat(500) {
                shadowOf(Looper.getMainLooper()).idle()
                if (!share.sendingSelection) return
                Thread.sleep(10)
            }
            error("Device send did not finish")
        }
        send(listOf(local))
        assertTrue(sent.isEmpty())
        unavailable = local.id
        send(clips)
        assertEquals(false, share.selectionSucceeded)
        assertEquals(setOf(local.id, text.id), share.selection.selectedIds)
        assertTrue(sent.isEmpty())
        unavailable = null
        acknowledgeText = false
        send(clips)
        assertEquals(setOf(text.id), share.selection.selectedIds)
        assertEquals(false, share.selectionSucceeded)
        acknowledgeText = true
        send(listOf(text))
        assertEquals(true, share.selectionSucceeded)
        assertFalse(share.selection.selectionActive)
        assertEquals(listOf("mac"), sent.map { it.first })
        assertEquals(listOf("text/mac", "text/mac"), history)
    }

    @Test
    fun unavailableOrHiddenAttachmentAndUnpairedTargetCannotTriggerPartialSend() = runBlocking {
        suspend fun rejected() {
            val result = runCatching { repository.sendCircle(context, batch(local, synced), listOf(mac), "") }
            assertTrue(result.isFailure)
            assertTrue(history.isEmpty())
            assertTrue(sent.isEmpty())
            assertFalse(SendStageManager.hasActiveStaging())
        }
        unavailable = synced.id
        rejected()
        unavailable = null
        hidden = local.id
        rejected()
        hidden = null
        peers = listOf(pc)
        rejected()
    }

    private fun settle(done: () -> Boolean) {
        repeat(500) {
            shadowOf(Looper.getMainLooper()).idle()
            if (done()) return
            Thread.sleep(10)
        }
        error("Share operation did not finish")
    }

    @Test
    fun dockSharePreservesPerPeerPartialOutcomesAcrossRetryAndRotationWithoutResendingDeliveredWork() {
        val store = ViewModelStore()
        fun model() = ViewModelProvider(store, object : ViewModelProvider.Factory {
            @Suppress("UNCHECKED_CAST")
            override fun <T : ViewModel> create(modelClass: Class<T>): T = InAppShare(repository) as T
        })[InAppShare::class.java]

        val textA = testClip("first note", id = "text-a")
        val textB = testClip("second note", id = "text-b")
        val clips = listOf(local, textA, textB)
        val share = model()
        share.selection.selectAll(clips.map { it.id })
        share.open(clips, fromSelection = true)

        val draft = checkNotNull(share.draft)
        val session = draft.circleSession
        draft.state.circleDeviceIds = setOf(mac.deviceId, pc.deviceId)

        // Attempt 1: mac gets file offer + textA (misses textB); pc fails file offer + gets textB (misses textA).
        sendResponseRule = { id ->
            if (id == mac.deviceId) testFileOffer(id, "offer-mac")
            else JSONObject().put("ok", false)
        }
        textAckRule = { itemId, deviceId ->
            (deviceId == mac.deviceId && itemId == textA.id) || (deviceId == pc.deviceId && itemId == textB.id)
        }
        session.send { progress ->
            repository.sendCircle(context, checkNotNull(share.batch), listOf(mac, pc), "note", progress)
        }
        settle { !draft.state.busy }

        // Sheet stays open with honest error and per-peer progress preserved across configuration change.
        val recreated = model()
        assertSame(draft, recreated.draft)
        assertSame(session, recreated.draft?.circleSession)
        assertNotNull(recreated.batch)
        assertNull(recreated.finished)
        assertNotNull(draft.state.error)
        assertEquals(setOf(mac.deviceId, pc.deviceId), draft.state.circleDeviceIds)
        assertEquals(setOf(mac.deviceId), session.progress.offeredFilePeers)
        assertEquals(
            mapOf(mac.deviceId to setOf(textA.id), pc.deviceId to setOf(textB.id)),
            session.progress.deliveredTextByPeer
        )

        // Attempt 2 (retry): only pc gets the file offer and only the two missing text pairs are retried.
        sendResponseRule = null
        textAckRule = null
        acknowledgeText = true
        session.send { progress ->
            val retryPeers = listOf(mac, pc).filter { it.deviceId in draft.state.circleDeviceIds }
            repository.sendCircle(context, checkNotNull(recreated.batch), retryPeers, "note", progress)
        }
        settle { !draft.state.busy }

        val offeredPeers = synchronized(sendLock) { sent.map { it.first } }
        assertEquals(3, offeredPeers.size)
        assertEquals(setOf("mac", "pc"), offeredPeers.take(2).toSet())
        assertEquals(listOf("pc"), offeredPeers.drop(2))
        assertEquals(
            listOf("text-a/mac", "text-b/mac", "text-a/pc", "text-b/pc", "text-b/mac", "text-a/pc"),
            history
        )
        assertNull(recreated.batch)
        assertNotNull(recreated.finished)
        assertFalse(recreated.selection.selectionActive)
        assertEquals(true, recreated.selectionSucceeded)
    }

    @Test
    fun unconfirmedFileOfferGivesHonestResultAndPreservesMissingCompanionTextWithoutReOffering() {
        val text = testClip("companion", id = "text")

        // 1) Dock Share sheet: unconfirmed file offer + failed companion text.
        val share = InAppShare(repository)
        share.selection.selectAll(listOf(local.id, text.id))
        share.open(listOf(local, text), fromSelection = true)
        val draft = checkNotNull(share.draft)
        val session = draft.circleSession
        draft.state.circleDeviceIds = setOf(mac.deviceId)
        sendResponseRule = { JSONObject().put("ok", true).put("unconfirmed", true) }
        acknowledgeText = false

        session.send { progress ->
            repository.sendCircle(context, checkNotNull(share.batch), listOf(mac), "", progress)
        }
        settle { !draft.state.busy }

        assertNotNull(share.batch)
        assertNull(share.finished)
        assertTrue(draft.state.error.orEmpty().contains("Check recent transfers before retrying"))
        assertTrue(draft.state.error.orEmpty().contains("0 of 1 text clip deliveries"))
        assertEquals(setOf(mac.deviceId), draft.state.circleDeviceIds)
        assertEquals(setOf(mac.deviceId), session.progress.unconfirmedFilePeers)

        // Retrying delivers only the missing text without re-offering the unconfirmed file,
        // and still keeps the honest unconfirmed warning instead of reporting full confirmation.
        acknowledgeText = true
        session.send { progress ->
            repository.sendCircle(context, checkNotNull(share.batch), listOf(mac), "", progress)
        }
        settle { !draft.state.busy }

        assertEquals(1, sent.size)
        assertEquals(listOf("text/mac", "text/mac"), history)
        assertNotNull(share.batch)
        assertNull(share.finished)
        assertTrue(draft.state.circleDeviceIds.isEmpty())
        assertTrue(draft.state.error.orEmpty().contains("Check recent transfers before retrying"))
        assertTrue(draft.state.error.orEmpty().contains("1 of 1 text clip deliveries"))

        // 2) Direct selection send: unconfirmed single image must NOT report selectionSucceeded = true.
        sent.clear()
        history.clear()
        val direct = InAppShare(repository)
        val target = DropTarget(DropTargetKind.DEVICE, "Laptop", deviceId = mac.deviceId)
        sendResponseRule = { JSONObject().put("ok", true).put("data", JSONObject()) }
        direct.selection.selectAll(listOf(local.id))
        direct.selection.requestSendToDevice(target)
        direct.sendSelection(context, listOf(local), mac)
        settle { !direct.sendingSelection }

        assertEquals(false, direct.selectionSucceeded)
        assertTrue(direct.finished.orEmpty().contains("Check recent transfers before retrying"))
        assertFalse(direct.selection.selectionActive)

        // 3) Direct selection send: unconfirmed image + failed text keeps ONLY missing text for retry.
        sent.clear()
        history.clear()
        direct.messageShown()
        sendResponseRule = { JSONObject().put("ok", true).put("unconfirmed", true) }
        acknowledgeText = false
        direct.selection.selectAll(listOf(local.id, text.id))
        direct.selection.requestSendToDevice(target)
        direct.sendSelection(context, listOf(local, text), mac)
        settle { !direct.sendingSelection }

        assertEquals(false, direct.selectionSucceeded)
        assertEquals(setOf(text.id), direct.selection.selectedIds)
        assertTrue(direct.finished.orEmpty().contains("Check recent transfers before retrying"))

        acknowledgeText = true
        direct.selection.requestSendToDevice(target)
        direct.sendSelection(context, listOf(text), mac)
        settle { !direct.sendingSelection }

        assertEquals(1, sent.size)
        assertEquals(listOf("text/mac", "text/mac"), history)
        assertEquals(true, direct.selectionSucceeded)
        assertFalse(direct.selection.selectionActive)
    }

    @Test
    fun failedFileOfferOnMixedSelectionPreservesBothImageAndCompanionText() {
        val text = testClip("keep me", id = "text")
        val share = InAppShare(repository)
        share.selection.selectAll(listOf(local.id, text.id))
        share.open(listOf(local, text), fromSelection = true)
        val draft = checkNotNull(share.draft)
        val session = draft.circleSession
        draft.state.circleDeviceIds = setOf(mac.deviceId)
        sendResponseRule = { JSONObject().put("ok", false) }

        session.send { progress ->
            repository.sendCircle(context, checkNotNull(share.batch), listOf(mac), "", progress)
        }
        settle { !draft.state.busy }

        assertNotNull(share.batch)
        assertNull(share.finished)
        assertNotNull(draft.state.error)
        assertTrue(history.isEmpty())
        assertEquals(setOf(mac.deviceId), draft.state.circleDeviceIds)

        // Closing after an all-failed attempt preserves the entire selection (neither image nor text dropped).
        share.close()
        assertEquals(setOf(local.id, text.id), share.selection.selectedIds)
    }

    @Test
    fun dismissingDockShareAfterPartialFailureNarrowsSelectionToOnlyRemainingWork() {
        val text = testClip("companion", id = "text")
        val share = InAppShare(repository)
        share.selection.selectAll(listOf(local.id, text.id))

        // Dismissing without sending keeps the whole selection intact.
        share.open(listOf(local, text), fromSelection = true)
        share.close()
        assertEquals(setOf(local.id, text.id), share.selection.selectedIds)

        // After offering the image while companion text fails, dismissing keeps only the missing text selected.
        share.open(listOf(local, text), fromSelection = true)
        val draft = checkNotNull(share.draft)
        val session = draft.circleSession
        acknowledgeText = false
        session.send { progress ->
            repository.sendCircle(context, checkNotNull(share.batch), listOf(mac), "", progress)
        }
        settle { !draft.state.busy }

        share.close()
        assertEquals(setOf(text.id), share.selection.selectedIds)
    }

    @Test
    fun reopeningAnUnconfirmedDockShareKeepsItsWarningAndNeverReoffers() {
        val share = InAppShare(repository)
        share.selection.selectAll(listOf(local.id))
        share.open(listOf(local), fromSelection = true)
        sendResponseRule = { JSONObject().put("ok", false).put("unconfirmed", true) }
        val first = checkNotNull(share.draft)
        first.circleSession.send { progress ->
            repository.sendCircle(context, checkNotNull(share.batch), listOf(mac), "", progress)
        }
        settle { !first.state.busy }
        share.close()
        assertEquals(setOf(local.id), share.selection.selectedIds)
        share.open(listOf(local), fromSelection = true)
        val reopened = checkNotNull(share.draft)
        assertTrue(reopened.state.circleDeviceIds.isEmpty())
        assertTrue(reopened.state.error.orEmpty().contains("Check recent transfers"))
        reopened.circleSession.send { progress ->
            repository.sendCircle(context, checkNotNull(share.batch), listOf(mac), "", progress)
        }
        settle { !reopened.state.busy }
        assertEquals(1, sent.size)
        assertEquals(setOf(mac.deviceId), reopened.circleSession.progress.unconfirmedFilePeers)
    }

    @Test
    fun reopenedDockShareOnlyRetriesTheMissingDeviceForTheSameImageSelection() {
        val share = InAppShare(repository)
        share.selection.selectAll(listOf(local.id))
        share.open(listOf(local), fromSelection = true)
        sendResponseRule = { id ->
            if (id == mac.deviceId) testFileOffer(id, "offer-mac")
            else JSONObject().put("ok", false)
        }
        val firstDraft = checkNotNull(share.draft)
        firstDraft.circleSession.send { progress ->
            repository.sendCircle(context, checkNotNull(share.batch), listOf(mac, pc), "", progress)
        }
        settle { !firstDraft.state.busy }
        share.close()
        assertNull(share.batch)
        assertEquals(setOf(local.id), share.selection.selectedIds)

        share.open(listOf(local), fromSelection = true)
        val reopened = checkNotNull(share.draft)
        assertEquals(setOf(pc.deviceId), reopened.state.circleDeviceIds)
        assertEquals(setOf(mac.deviceId), reopened.circleSession.progress.offeredFilePeers)
        sendResponseRule = null
        reopened.circleSession.send { progress ->
            // Even if the user selects all, the original offer must not be repeated.
            repository.sendCircle(context, checkNotNull(share.batch), listOf(mac, pc), "", progress)
        }
        settle { !reopened.state.busy }
        assertEquals(listOf(pc.deviceId), sent.drop(2).map { it.first })
        assertFalse(share.selection.selectionActive)
        assertNull(share.batch)

        share.selection.selectAll(listOf(local.id))
        share.open(listOf(local), fromSelection = true)
        assertTrue(checkNotNull(share.draft).circleSession.progress.offeredFilePeers.isEmpty())
    }

    @Test
    fun deselectingAndPickingTheSameImageStartsANewDockShare() {
        val share = InAppShare(repository)
        share.selection.selectAll(listOf(local.id))
        share.open(listOf(local), fromSelection = true)
        sendResponseRule = { id ->
            if (id == mac.deviceId) testFileOffer(id, "offer-mac") else JSONObject().put("ok", false)
        }
        val draft = checkNotNull(share.draft)
        draft.circleSession.send { progress ->
            repository.sendCircle(context, checkNotNull(share.batch), listOf(mac, pc), "", progress)
        }
        settle { !draft.state.busy }
        share.close()
        share.selection.toggle(local.id)
        share.selection.toggle(local.id)
        share.open(listOf(local), fromSelection = true)
        val fresh = checkNotNull(share.draft)
        assertTrue(fresh.state.circleDeviceIds.isEmpty())
        assertTrue(fresh.circleSession.progress.offeredFilePeers.isEmpty())
    }

    @Test
    fun pendingSharePartialMultiDeviceOfferRetriesOnlyTheFailedPeer() = runBlocking {
        val pending = PendingShare(
            attachments = emptyList(),
            caption = "",
            texts = listOf("shared externally"),
            save = { error("Should not store subset text") }
        )
        sendResponseRule = { id ->
            if (id == mac.deviceId) testFileOffer(id, "ext-mac")
            else JSONObject().put("ok", false)
        }
        val draft = ShareDraftState()
        val selected = listOf(mac, pc)
        peers = selected + pc.copy(deviceId = "tablet", deviceName = "Tablet")
        assertTrue(draft.pendingCircleUsesFiles(pending, false, selected, peers))
        draft.keepPendingCircleFileRoute()
        val first = repository.sendCircleResult(context, pending, listOf(mac, pc), "hello")
        assertEquals(setOf(mac.deviceId), first.offeredFilePeers)
        assertEquals(setOf(pc.deviceId), first.failedFilePeers)
        assertTrue(first.hasRetryableFailures)
        assertFalse(first.fullyConfirmed)

        sendResponseRule = null
        val progress = CircleShareProgress().merge(first)
        peers = listOf(pc)
        assertTrue(pending.storedForCircle(peers, peers))
        assertTrue(draft.pendingCircleUsesFiles(pending, false, peers, peers))
        val retry = repository.sendCircleResult(context, pending, peers, "hello", progress)
        assertTrue(retry.fullyConfirmed)
        assertEquals(setOf(pc.deviceId), retry.offeredFilePeers)
        val offeredPeers = synchronized(sendLock) { sent.map { it.first } }
        assertEquals(3, offeredPeers.size)
        assertEquals(setOf("mac", "pc"), offeredPeers.take(2).toSet())
        assertEquals(listOf("pc"), offeredPeers.drop(2))
    }
}
