package org.unisync.android.ui

import android.content.Context
import android.os.Looper
import androidx.compose.material3.SnackbarHostState
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.cancel
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withTimeout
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
import org.unisync.android.ui.state.spokenSummary
import org.unisync.android.ui.state.withSenderMuted
import org.unisync.android.ui.theme.UniSyncPrefsState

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
