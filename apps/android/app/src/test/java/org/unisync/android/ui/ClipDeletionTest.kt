package org.unisync.android.ui

import androidx.activity.ComponentDialog
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.test.assertHeightIsAtLeast
import androidx.compose.ui.test.assertIsOff
import androidx.compose.ui.test.assertIsOn
import androidx.compose.ui.test.junit4.createComposeRule
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import androidx.compose.ui.unit.dp
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config
import org.robolectric.shadows.ShadowDialog
import org.unisync.android.nativebridge.OtpInfo
import org.unisync.android.nativebridge.UniSyncBridge
import org.unisync.android.testClip
import org.unisync.android.ui.components.ClipDeletion
import org.unisync.android.ui.state.PendingDeletes
import org.unisync.android.ui.theme.UniSyncPrefsState
import org.unisync.android.ui.theme.UniSyncTheme
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [35])
class ClipDeletionTest {
    @get:Rule val compose = createComposeRule()
    private val context get() = RuntimeEnvironment.getApplication()
    private val prefs by lazy { UniSyncPrefsState(context) }
    private val clip = testClip("Example", id = "first")
    private val other = testClip("Other", id = "second")
    private val pinned = clip.copy(isPinned = true)
    private val removed = mutableListOf<String>()
    private val confirmations = mutableListOf<Boolean>()
    private var currentSpace = "work"
    private var commitRemoval: (() -> Unit) -> Unit = { it() }
    private val deletion by lazy {
        val requestedSpace = currentSpace
        ClipDeletion(prefs, isCurrent = { currentSpace == requestedSpace }) { clips, confirmed, onRemoved ->
            confirmations += confirmed
            removed.addAll(clips.map { it.id })
            commitRemoval(onRemoved)
        }
    }
    private val skip get() = compose.onNodeWithText("Don’t ask again for single clips")
    private var visible by mutableStateOf(listOf(clip, other))

    private fun show() {
        compose.setContent {
            UniSyncTheme(prefs.themeMode, prefs.accent) {
                TextButton(onClick = { deletion.request(visible.take(1)) }) { Text("Delete first clip") }
                deletion.Confirmation(visible, 60)
            }
        }
    }

    @Test
    fun skipRequiresConfirmAndIsResetWhenScopeChanges() {
        show()
        compose.onNodeWithText("Delete first clip").performClick()
        compose.onNodeWithText("Delete clip?").assertExists()
        compose.onNodeWithText("this device and your paired devices", substring = true).assertExists()
        skip.assertIsOff().assertHeightIsAtLeast(48.dp).performClick().assertIsOn()
        compose.onNodeWithText("Cancel").performClick()
        assertTrue(removed.isEmpty())
        assertTrue(UniSyncPrefsState(context).confirmClipDelete)

        compose.onNodeWithText("Delete first clip").performClick()
        skip.assertIsOff().performClick()
        compose.onNodeWithText("Delete").assertHeightIsAtLeast(48.dp).performClick()
        assertFalse(UniSyncPrefsState(context).confirmClipDelete)
        compose.runOnIdle { deletion.request(listOf(other)) }
        assertEquals(listOf("first", "second"), removed)
        assertEquals(listOf(true, false), confirmations)
        compose.runOnIdle {
            prefs.updateLocalOnlyDeletes(true)
            deletion.request(listOf(clip))
        }
        assertTrue(UniSyncPrefsState(context).confirmClipDelete)
        compose.onNodeWithText("this device only", substring = true).assertExists()
        compose.runOnIdle {
            (ShadowDialog.getLatestDialog() as ComponentDialog).onBackPressedDispatcher.onBackPressed()
        }
        compose.onNodeWithText("Delete clip?").assertDoesNotExist()
        assertEquals(2, removed.size)
    }

    @Test
    fun rejectedOrDelayedDeleteDoesNotDisableConfirmations() {
        var complete: (() -> Unit)? = null
        commitRemoval = { complete = it }
        show()
        compose.onNodeWithText("Delete first clip").performClick()
        skip.performClick().assertIsOn()
        compose.onNodeWithText("Delete").performClick()
        assertTrue(UniSyncPrefsState(context).confirmClipDelete)
        currentSpace = "both"
        compose.runOnIdle { checkNotNull(complete).invoke() }
        assertTrue(UniSyncPrefsState(context).confirmClipDelete)
    }

    @Test
    fun staleWorkConfirmationCannotDeleteOrSaveAnOptOutInBothSpaces() {
        show()
        compose.onNodeWithText("Delete first clip").performClick()
        skip.performClick().assertIsOn()
        // Keep the old dialog rendered to exercise a switch just before recomposition.
        currentSpace = "both"
        compose.onNodeWithText("Delete").performClick()
        compose.onNodeWithText("Delete clip?").assertDoesNotExist()
        assertTrue(removed.isEmpty())
        assertTrue(UniSyncPrefsState(context).confirmClipDelete)
        prefs.updateConfirmClipDelete(false)
        compose.runOnIdle { deletion.request(listOf(other)) }
        assertTrue(removed.isEmpty())
    }

    @Test
    fun singleClipOptOutNeverSkipsPinnedBatchOrCodeConfirmation() {
        prefs.updateConfirmClipDelete(false)
        visible = listOf(pinned, other)
        show()
        compose.onNodeWithText("Delete first clip").performClick()
        compose.onNodeWithText("Delete pinned clip?").assertExists()
        skip.assertDoesNotExist()
        compose.onNodeWithText("Cancel").performClick()
        compose.runOnIdle { deletion.request(visible) }
        compose.onNodeWithText("Includes 1 pinned clip.", substring = true).assertExists()
        skip.assertDoesNotExist()
        compose.onNodeWithText("Cancel").performClick()
        compose.runOnIdle {
            visible = listOf(clip, other)
            deletion.request(visible)
        }
        compose.onNodeWithText("Delete 2 clips?").assertExists()
        skip.assertDoesNotExist()
        assertTrue(removed.isEmpty())
        compose.onNodeWithText("Delete 2").performClick()
        assertEquals(listOf("first", "second"), removed)
        compose.runOnIdle {
            visible = listOf(clip.copy(otpInfo = OtpInfo("123456", "123456")))
            deletion.request(visible)
        }
        compose.onNodeWithText("Delete clip containing this code?").assertExists()
        skip.assertDoesNotExist()
        assertEquals(2, removed.size)
    }

    @Test
    fun dialogTracksPinChangesAndDisappearsWhenTheTargetLeavesTheSpace() {
        show()
        compose.onNodeWithText("Delete first clip").performClick()
        skip.performClick()
        compose.runOnIdle { visible = listOf(other, pinned) }
        compose.onNodeWithText("Delete pinned clip?").assertExists()
        skip.assertDoesNotExist()
        compose.runOnIdle { visible = listOf(other) }
        compose.onNodeWithText("Delete pinned clip?").assertDoesNotExist()
        compose.runOnIdle { visible = listOf(clip, other) }
        compose.waitForIdle()
        assertFalse(deletion.confirming)
        assertTrue(removed.isEmpty())
        assertTrue(prefs.confirmClipDelete)
    }

    @Test
    fun mainClipsReturnsTheOriginalRevisionAndRetiresAStaleUndo() {
        val saved = UniSyncBridge.workspaceInvokerForTesting
        val calls = java.util.concurrent.CopyOnWriteArrayList<JSONObject>()
        val visible = CountDownLatch(1)
        try {
            UniSyncBridge.workspaceInvokerForTesting = { op, json ->
                val args = JSONObject(json)
                calls.add(args)
                val data = when (op) {
                    "shelf.clip.action" -> if (args.getString("action") == "delete_unconfirmed") {
                        val revision = JSONObject().put("item_id", clip.id).put("space", JSONObject.NULL)
                            .put("change", JSONObject().put("Local", JSONObject().put("deleted_at_ms", 1234L)))
                        JSONObject().put("undo_revisions", JSONObject().put(clip.id, revision))
                    } else JSONObject().put("affected_count", 0)
                    "workspace.visible" -> {
                        visible.countDown()
                        JSONObject().put("visible", false)
                    }
                    else -> error(op)
                }
                JSONObject().put("ok", true).put("data", data).toString()
            }
            PendingDeletes.schedule(clip.id, localOnly = true, confirmed = false, space = "work")
            PendingDeletes.undo(clip.id)
            assertTrue(visible.await(5, TimeUnit.SECONDS))
            assertTrue(calls.first().getBoolean("local_only"))
            assertEquals("work", calls.first().getString("expected_scope"))
            assertEquals("undo_delete", calls[1].getString("action"))
            assertEquals(1234L, calls[1].getJSONObject("undo_revision").getJSONObject("change").getJSONObject("Local").getLong("deleted_at_ms"))
            assertFalse(clip.id in PendingDeletes.pending.value)
        } finally {
            UniSyncBridge.workspaceInvokerForTesting = saved
        }
    }

    @Test
    fun rejectedRestoreCanBeRetriedInItsOriginalSpace() {
        val remove = PendingDeletes.engineDelete
        val restore = PendingDeletes.engineRestore
        val restored = CountDownLatch(1)
        try {
            PendingDeletes.engineDelete = { _, _, _, _ -> JSONObject() }
            PendingDeletes.engineRestore = { _, _ -> error("Space changed") }
            PendingDeletes.schedule(clip.id, localOnly = true, confirmed = false, space = "Personal")
            val offer = PendingDeletes.pending.value.getValue(clip.id)
            PendingDeletes.undo(clip.id)
            compose.waitUntil(5_000) { PendingDeletes.pending.value[clip.id] === offer }
            assertEquals("Personal", offer.space)
            PendingDeletes.engineRestore = { _, _ -> restored.countDown(); true }
            PendingDeletes.undo(clip.id)
            assertTrue(restored.await(5, TimeUnit.SECONDS))
            assertFalse(clip.id in PendingDeletes.pending.value)
        } finally {
            PendingDeletes.engineDelete = remove
            PendingDeletes.engineRestore = restore
        }
    }

    @Test
    fun aSecondDeleteWaitsForThePreviousUndo() {
        val remove = PendingDeletes.engineDelete
        val restore = PendingDeletes.engineRestore
        val restoring = CountDownLatch(1)
        val allowRestore = CountDownLatch(1)
        val removedAgain = CountDownLatch(1)
        val calls = java.util.concurrent.CopyOnWriteArrayList<String>()
        try {
            PendingDeletes.engineDelete = { _, _, _, _ ->
                calls.add("delete")
                if (calls.size > 1) removedAgain.countDown()
                JSONObject()
            }
            PendingDeletes.engineRestore = { _, _ ->
                restoring.countDown()
                check(allowRestore.await(5, TimeUnit.SECONDS))
                calls.add("restore")
            }
            PendingDeletes.schedule(clip.id, true)
            PendingDeletes.undo(clip.id)
            assertTrue(restoring.await(5, TimeUnit.SECONDS))
            PendingDeletes.schedule(clip.id, true)
            assertFalse(removedAgain.await(50, TimeUnit.MILLISECONDS))
            allowRestore.countDown()
            assertTrue(removedAgain.await(5, TimeUnit.SECONDS))
            assertEquals(listOf("delete", "restore", "delete"), calls)
            assertTrue(clip.id in PendingDeletes.pending.value)
        } finally {
            allowRestore.countDown()
            PendingDeletes.engineRestore = { _, _ -> true }
            PendingDeletes.undo(clip.id)
            PendingDeletes.engineDelete = remove
            PendingDeletes.engineRestore = restore
        }
    }

    @Test
    fun immediateUndoWaitsForNativeDeletionAndRestoresOnlyOnce() {
        val remove = PendingDeletes.engineDelete
        val restore = PendingDeletes.engineRestore
        val started = CountDownLatch(1)
        val release = CountDownLatch(1)
        val restored = CountDownLatch(1)
        val calls = mutableListOf<String>()
        try {
            PendingDeletes.engineDelete = { id, _, _, _ ->
                started.countDown()
                check(release.await(5, TimeUnit.SECONDS))
                calls.add("delete $id")
                JSONObject().put("revision", 42)
            }
            PendingDeletes.engineRestore = { id, revision ->
                calls.add("restore $id ${revision.getInt("revision")}")
                restored.countDown()
                true
            }
            PendingDeletes.schedule(clip.id, true)
            assertTrue(started.await(5, TimeUnit.SECONDS))
            PendingDeletes.undo(clip.id)
            PendingDeletes.undo(clip.id)
            assertFalse(clip.id in PendingDeletes.pending.value)
            assertFalse(restored.await(50, TimeUnit.MILLISECONDS))
            release.countDown()
            assertTrue(restored.await(5, TimeUnit.SECONDS))
            assertEquals(listOf("delete first", "restore first 42"), calls)
        } finally {
            release.countDown()
            PendingDeletes.engineDelete = remove
            PendingDeletes.engineRestore = restore
        }
    }
}
