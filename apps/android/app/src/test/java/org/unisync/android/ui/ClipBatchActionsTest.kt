package org.unisync.android.ui

import android.content.Context
import android.os.Looper
import androidx.compose.material3.SnackbarHostState
import androidx.compose.material3.SnackbarResult
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.cancel
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.job
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withTimeout
import kotlinx.coroutines.launch
import org.json.JSONObject
import org.junit.After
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
import org.unisync.android.clipboard.clipboardManager
import org.unisync.android.clipboard.writeRemoteClip
import org.unisync.android.clipboard.writeTextClip
import org.unisync.android.nativebridge.ItemText
import org.unisync.android.nativebridge.OtpConfig
import org.unisync.android.nativebridge.OtpInfo
import org.unisync.android.nativebridge.UniSyncBridge
import org.unisync.android.testClip
import org.unisync.android.ui.screens.canCopyTogether
import org.unisync.android.ui.state.ClipActions
import org.unisync.android.ui.state.PendingDeletes
import org.unisync.android.ui.state.copyTogether
import org.unisync.android.ui.state.deleteTogether
import org.unisync.android.ui.state.otpSender
import org.unisync.android.ui.state.pinTogether
import org.unisync.android.ui.state.showClipResult
import org.unisync.android.ui.state.spokenSummary
import org.unisync.android.ui.state.withSenderMuted
import org.unisync.android.ui.theme.UniSyncPrefsState
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class ClipBatchActionsTest {
    private val context: Context get() = RuntimeEnvironment.getApplication()
    private val scope = CoroutineScope(Job() + Dispatchers.Main)
    private val file = testClip("report.pdf", id = "file").copy(primaryType = "File", fileName = "report.pdf")

    @After
    fun tearDown() {
        scope.cancel()
        UniSyncBridge.resetTestingHooks()
    }

    @Test
    fun lateRemovalDoesNotShowUndoAfterNativeSpaceChange() = runBlocking {
        val item = testClip("Temporary", id = "work-clip")
        val snackbar = SnackbarHostState()
        var summaryRead = false
        UniSyncBridge.workspaceInvokerForTesting = { op, json ->
            val args = JSONObject(json)
            val data = when (op) {
                "workspace.summary" -> {
                    summaryRead = true
                    JSONObject().put("spaces", true).put("scope", "both")
                }
                "shelf.clip.action" -> if (args.getString("action") == "delete_for_undo") {
                    check(args.getString("expected_scope") == "work")
                    JSONObject().put("undo_revisions", JSONObject().put(item.id, JSONObject()))
                } else JSONObject().put("affected_count", 1)
                else -> error(op)
            }
            JSONObject().put("ok", true).put("data", data).toString()
        }
        try {
            withTimeout(5_000) {
                coroutineScope {
                    val actions = ClipActions(context, this, snackbar, UniSyncPrefsState(context), { true }) { _, _ -> }
                    actions.deleteTogether(listOf(item), confirmed = true, space = "work", onRemoved = {
                        error("The old dialog must not save its opt-out in the new Space")
                    }) { "work" }
                }
            }
            assertTrue(summaryRead)
            assertNull(snackbar.currentSnackbarData)
            assertEquals("work", PendingDeletes.pending.value[item.id]?.space)
        } finally {
            val restore = PendingDeletes.engineRestore
            PendingDeletes.engineRestore = { _, _ -> true }
            PendingDeletes.undo(item.id)
            PendingDeletes.engineRestore = restore
        }
    }

    @Test
    fun slowFullTextCopyCannotOverwriteANewerCopy() = afterSlowCopy("Newer", notice = "Copied") {
        it.copy(testClip("Newer", id = "fast"))
    }

    @Test
    fun failedNewerCopyDoesNotDiscardThePendingCopy() = afterSlowCopy("First full text") {
        it.copy(testClip("Broken", id = "broken").copy(textSpilled = true))
    }

    @Test
    fun slowCopyPreservesANewerRemoteWrite() = afterSlowCopy("Remote", notice = "A newer clip was copied") {
        context.writeRemoteClip(testClip("Remote"), System.currentTimeMillis())
    }

    @Test
    fun slowCopyPreservesANewerWriteFromAnotherScreen() = afterSlowCopy("Other screen") {
        context.writeTextClip("UniSync", "Other screen")
    }

    @Test
    fun slowCopyPreservesANewerBatch() = afterSlowCopy("One\nTwo", notice = "Copied 2 clips") {
        it.copyTogether(listOf(testClip("One", id = "1"), testClip("Two", id = "2")))
    }

    @Test
    fun slowBatchPreservesANewerSingleCopy() = afterSlowCopy("Single", batch = true, notice = "Copied") {
        it.copy(testClip("Single", id = "fast"))
    }

    private fun afterSlowCopy(
        expected: String,
        batch: Boolean = false,
        notice: String? = null,
        next: (ClipActions) -> Unit
    ) {
        val started = CountDownLatch(1)
        val release = CountDownLatch(1)
        UniSyncBridge.workspaceInvokerForTesting = { _, _ -> """{"ok":true,"data":{"visible":true}}""" }
        val snackbar = SnackbarHostState()
        val actions = ClipActions(
            context, scope, snackbar, UniSyncPrefsState(context), { true },
            loadText = { id ->
                if (id == "broken") return@ClipActions null
                started.countDown()
                check(release.await(10, TimeUnit.SECONDS))
                ItemText("First full text", null, null)
            }
        ) { _, _ -> }
        val clipboard = clipboardManager(context)
        fun await(condition: () -> Boolean) {
            val deadline = System.nanoTime() + 5_000_000_000L
            while (!condition() && System.nanoTime() < deadline) {
                shadowOf(Looper.getMainLooper()).idle()
                Thread.sleep(5)
            }
            assertTrue(condition())
        }

        val first = testClip("First", id = "slow").copy(textSpilled = true)
        if (batch) actions.copyTogether(listOf(first, testClip("Second"))) else actions.copy(first)
        val slow = scope.coroutineContext.job.children.single()
        try {
            await { started.count == 0L }
            next(actions)
            await {
                clipboard.primaryClip?.getItemAt(0)?.text == expected ||
                    snackbar.currentSnackbarData?.visuals?.message == "Couldn’t load the complete clip"
            }
        } finally {
            release.countDown()
        }
        await { slow.isCompleted }
        assertEquals(expected, clipboard.primaryClip?.getItemAt(0)?.text)
        if (notice != null) {
            shadowOf(Looper.getMainLooper()).idle()
            assertEquals(notice, snackbar.currentSnackbarData?.visuals?.message)
        }
    }

    @Test
    fun selectedTextClipsAreCopiedInTheOrderShown() {
        UniSyncBridge.workspaceInvokerForTesting = { _, _ -> """{"ok":true,"data":{"visible":true}}""" }
        val actions = ClipActions(context, scope, SnackbarHostState(), UniSyncPrefsState(context), { true }) { _, _ -> }
        clipboardManager(context).clearPrimaryClip()
        actions.copyTogether(listOf(testClip("one", id = "1"), testClip("two", id = "2")))
        val deadline = System.currentTimeMillis() + 5_000
        while (clipboardManager(context).primaryClip == null && System.currentTimeMillis() < deadline) {
            shadowOf(Looper.getMainLooper()).idle()
            Thread.sleep(5)
        }
        assertEquals("one\ntwo", clipboardManager(context).primaryClip?.getItemAt(0)?.text.toString())
    }

    @Test
    fun pinRequiresAConfirmedMutationEvenWhenTheBridgeCallSucceeded() {
        val response = JSONObject().put("ok", true)
        assertFalse(UniSyncBridge.pinApplied(response))
        val data = JSONObject().put("pinned", true).put("changed", false)
        response.put("data", data)
        assertFalse(UniSyncBridge.pinApplied(response))
        data.put("changed", true)
        assertTrue(UniSyncBridge.pinApplied(response))
        response.put("ok", false)
        assertFalse(UniSyncBridge.pinApplied(response))
    }

    @Test
    fun aDelayedResultWaitsForAnActiveUndo() {
        val snackbar = SnackbarHostState()
        val actions = ClipActions(context, scope, snackbar, UniSyncPrefsState(context), { true }) { _, _ -> }
        val looper = shadowOf(Looper.getMainLooper())
        scope.launch { snackbar.showSnackbar("Clip removed", actionLabel = "Undo") }
        looper.idle()
        val undo = checkNotNull(snackbar.currentSnackbarData)
        actions.message("Couldn't pin this clip")
        looper.idle()
        assertEquals(undo, snackbar.currentSnackbarData)
        undo.performAction()
        looper.idle()
        assertEquals("Couldn't pin this clip", snackbar.currentSnackbarData?.visuals?.message)
    }

    @Test
    fun fileSaveAndIncomingCopyWaitForUndoAndKeepTheirOwnActions() {
        val snackbar = SnackbarHostState()
        val looper = shadowOf(Looper.getMainLooper())
        var deletion: SnackbarResult? = null
        var arrival: SnackbarResult? = null
        scope.launch { deletion = snackbar.showSnackbar("Clip removed", actionLabel = "Undo") }
        looper.idle()
        val undo = checkNotNull(snackbar.currentSnackbarData)
        scope.launch { snackbar.showClipResult("File saved") }
        scope.launch { arrival = snackbar.showClipResult("From Studio Mac", actionLabel = "Copy") }
        looper.idle()
        assertEquals(undo, snackbar.currentSnackbarData)
        undo.performAction()
        looper.idle()
        assertEquals(SnackbarResult.ActionPerformed, deletion)
        val saved = checkNotNull(snackbar.currentSnackbarData)
        assertEquals("File saved", saved.visuals.message)
        saved.dismiss()
        looper.idle()
        val incoming = checkNotNull(snackbar.currentSnackbarData)
        assertEquals("Copy", incoming.visuals.actionLabel)
        incoming.performAction()
        looper.idle()
        assertEquals(SnackbarResult.ActionPerformed, arrival)
        assertEquals(null, snackbar.currentSnackbarData)
    }

    @Test
    fun pinFailuresAreVisibleAndDoNotStopTheRestOfTheSelection() {
        val snackbar = SnackbarHostState()
        var confirmed = false
        var rejected = false
        val actions = ClipActions(
            context, scope, snackbar, UniSyncPrefsState(context), { true },
            hapticConfirm = { confirmed = true },
            hapticReject = { rejected = true }
        ) { _, _ -> }
        val applied = mutableListOf<String>()
        val items = listOf("failed", "already", "gone", "success").map {
            testClip(it, id = it).copy(isPinned = it == "already")
        }
        actions.pinTogether(items, pinned = true) { id, pinned ->
            applied.add(id)
            check(id != "failed")
            pinned && id == "success"
        }
        val deadline = System.currentTimeMillis() + 5_000
        while (snackbar.currentSnackbarData == null && System.currentTimeMillis() < deadline) {
            shadowOf(Looper.getMainLooper()).idle()
            Thread.sleep(5)
        }
        assertEquals("Couldn't pin 2 clips", snackbar.currentSnackbarData?.visuals?.message)
        assertFalse(confirmed)
        assertTrue(rejected)
        assertEquals(listOf("failed", "gone", "success"), applied)
    }

    @Test
    fun attachmentsCanBeCopiedTogetherButNotMixedWithText() {
        assertTrue(canCopyTogether(listOf(file)))
        assertTrue(canCopyTogether(listOf(file, file.copy(id = "screenshot", primaryType = "Image"))))
        assertFalse(canCopyTogether(listOf(file, testClip("one"))))
        assertFalse(canCopyTogether(emptyList()))
    }

    @Test
    fun mutingAddsOnlyTheSenderAndCanBeUndone() {
        val start = OtpConfig(suppressedSenders = listOf("Shop"), suppressedApps = listOf("com.example"))
        val muted = start.withSenderMuted("Bank", true).withSenderMuted("BANK", true)
        assertEquals(listOf("Shop", "BANK"), muted.suppressedSenders)
        assertEquals(start.suppressedApps, muted.suppressedApps)
        assertEquals(start, muted.withSenderMuted("bank", false))
        assertNull(testClip("no code").otpSender)
    }

    @Test
    fun spokenSummariesNameTheClipButNeverReadACode() {
        assertEquals("Text, First line", testClip("First line\nsecond").spokenSummary())
        val code = testClip("Your code is 123 456").copy(otpInfo = OtpInfo("123 456", "123456"))
        assertFalse(code.spokenSummary().contains("123"))
    }
}
