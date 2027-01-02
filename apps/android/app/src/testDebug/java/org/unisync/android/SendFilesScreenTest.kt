package org.unisync.android

import androidx.compose.material3.SnackbarHostState
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.ui.test.assertIsDisplayed
import androidx.compose.ui.test.assertIsEnabled
import androidx.compose.ui.test.assertIsNotEnabled
import androidx.compose.ui.test.assertIsOff
import androidx.compose.ui.test.assertIsOn
import androidx.compose.ui.test.assertWidthIsAtLeast
import androidx.compose.ui.test.junit4.createComposeRule
import androidx.compose.ui.test.onAllNodesWithText
import androidx.compose.ui.test.onNodeWithContentDescription
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import androidx.compose.ui.test.performScrollTo
import androidx.compose.ui.unit.dp
import androidx.lifecycle.viewmodel.compose.viewModel
import org.json.JSONArray
import org.json.JSONObject
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config
import org.unisync.android.nativebridge.EngineStatus
import org.unisync.android.nativebridge.PeerInfo
import org.unisync.android.nativebridge.UniSyncBridge
import org.unisync.android.ui.screens.SendFilesScreen
import org.unisync.android.ui.screens.incomingNoteParts
import org.unisync.android.ui.state.ClipActions
import org.unisync.android.ui.state.SendFilesModel
import org.unisync.android.ui.theme.UniSyncPrefs
import org.unisync.android.ui.theme.UniSyncPrefsState
import org.unisync.android.ui.theme.UniSyncTheme
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "w390dp-h840dp")
class SendFilesScreenTest {
    @get:Rule val compose = createComposeRule()

    @After fun clearTransferFixtures() { UniSyncBridge.transferListForTesting = null }

    private fun transfer(id: String, note: String?, status: String = "offered", direction: String = "incoming") =
        JSONObject().put("transfer_id", id).put("peer_device_name", "Mac")
            .put("direction", direction).put("status", status).put("note", note ?: JSONObject.NULL)

    private fun transfers(vararg rows: JSONObject) {
        UniSyncBridge.transferListForTesting = JSONObject().put("ok", true).put("data", JSONArray(rows.toList())).toString()
    }

    @Test
    fun rejectedUpdateReportsToTheRecreatedScreen() = recreateDuringUpdate(success = false)

    @Test
    fun acceptedUpdateRefreshesTheRecreatedPreferences() = recreateDuringUpdate(success = true)

    private fun recreateDuringUpdate(success: Boolean) {
        val context = RuntimeEnvironment.getApplication()
        val old = UniSyncPrefsState(context)
        val replacement = UniSyncPrefsState(context)
        val current = mutableStateOf(old)
        val oldHost = SnackbarHostState()
        val newHost = SnackbarHostState()
        val entered = CountDownLatch(1)
        val release = CountDownLatch(1)
        val model = SendFilesModel(configureTransfers = { _, _ ->
            entered.countDown()
            check(release.await(20, TimeUnit.SECONDS))
            if (success) JSONObject("""{"ok":true,"data":{"updated":true}}""")
            else JSONObject("""{"ok":false,"error":"Engine stopped"}""")
        })
        compose.setContent {
            viewModel { model }
            // Replace the entire screen, including the old scope, retaining only the activity model.
            val prefs = current.value
            key(prefs) {
                val host = if (prefs === old) oldHost else newHost
                val actions = ClipActions(context, rememberCoroutineScope(), host, prefs, { true }) { _, _ -> }
                UniSyncTheme(prefs.themeMode, prefs.accent) { SendFilesScreen(prefs, null, actions) }
            }
        }
        val toggle = compose.onNodeWithText("Automatically accept files from my devices")
        toggle.performScrollTo().performClick()
        try {
            assertTrue(entered.await(5, TimeUnit.SECONDS))
            compose.runOnIdle { current.value = replacement }
            compose.mainClock.advanceTimeByFrame()
            toggle.performScrollTo().assertIsOn().assertIsNotEnabled()
        } finally {
            release.countDown()
        }
        compose.waitUntil(5_000) { compose.runOnIdle { !model.configuringTransfers } }
        toggle.assertIsEnabled()
        assertTrue(old.autoAcceptTransfers)
        assertEquals(!success, replacement.autoAcceptTransfers)
        assertEquals(!success, UniSyncPrefs.autoAcceptTransfers(context))
        assertEquals(null, oldHost.currentSnackbarData)
        if (success) toggle.assertIsOff() else {
            toggle.assertIsOn()
            assertEquals("Engine stopped", newHost.currentSnackbarData?.visuals?.message)
        }
    }

    @Test
    fun longIncomingNoteKeepsBothNoticesAndDecisionsVisible() {
        val context = RuntimeEnvironment.getApplication()
        val prefs = UniSyncPrefsState(context)
        val sender = "A" + "\n".repeat(2047)
        val renamed = "Renamed paths include: draft.txt"
        val folders = "Created separate folders: Docs"
        val note = "$sender\n$renamed\n$folders"
        transfers(transfer("offer", note))
        compose.setContent {
            val actions = ClipActions(context, rememberCoroutineScope(), SnackbarHostState(), prefs, { true }) { _, _ -> }
            UniSyncTheme(prefs.themeMode, prefs.accent) { SendFilesScreen(prefs, null, actions) }
        }
        compose.waitUntil(5_000) { compose.onAllNodesWithText("From Mac").fetchSemanticsNodes().isNotEmpty() }
        compose.onNodeWithText("Accept").assertIsDisplayed()
        compose.onNodeWithText("Decline").assertIsDisplayed()
        compose.onNodeWithText(renamed, useUnmergedTree = true).assertIsDisplayed()
        compose.onNodeWithText(folders, useUnmergedTree = true).assertIsDisplayed()
        for (part in listOf(sender, renamed, folders)) {
            compose.onNodeWithContentDescription("Note: $part").assertExists()
        }
    }

    @Test
    fun bridgeDistinguishesNullAndLiteralTextAndCleansOnlyTheDisplayedNote() {
        UniSyncBridge.transferListForTesting =
            """{"ok":true,"data":[{"note":null},{},{"note":"null"},
                {"direction":"incoming","note":"\u0000\u001b\u200b\u202e"},
                {"direction":"incoming","note":"A\u0000\u001b\u200b\u202eB\r\n👩‍💻"}]}"""
        val transfers = UniSyncBridge.listTransfers()
        assertEquals(listOf(null, null, "null"), transfers.take(3).map { it.note })
        assertTrue(transfers[3].incomingNoteParts().isEmpty())
        assertEquals(listOf("AB\n👩‍💻"), transfers[4].incomingNoteParts())
        assertEquals("A\u0000\u001b\u200b\u202eB\r\n👩‍💻", transfers[4].note)
    }

    private fun noteParts(note: String): List<String> {
        transfers(transfer("offer", note))
        return UniSyncBridge.listTransfers().single().incomingNoteParts()
    }

    @Test
    fun noteKeepsSubdivisionFlagTags() {
        for (code in listOf("gbeng", "gbsct", "gbwls")) {
            val flag = buildString {
                appendCodePoint(0x1F3F4)
                code.forEach { appendCodePoint(0xE0000 + it.code) }
                appendCodePoint(0xE007F)
            }
            assertEquals(listOf(flag), noteParts(flag))
        }
    }

    @Test
    fun noteKeepsArabicMarkButDropsBidiOverride() {
        assertEquals(listOf("\u06DD١"), noteParts("\u06DD١\u202E"))
    }

    @Test
    fun noteSkipsInvisibleSenderBeforeNotice() {
        val notice = "Renamed paths include: draft.txt"
        for (invisible in listOf("\u200D", "\u3164")) {
            assertTrue(noteParts(invisible).isEmpty())
            assertEquals(listOf(notice), noteParts(invisible + "\n" + notice))
        }
    }

    @Test
    fun failedPreferenceCommitRestoresBothEngineAndSavedSetting() {
        val context = RuntimeEnvironment.getApplication()
        val applied = mutableListOf<Boolean>()
        val model = SendFilesModel(
            configureTransfers = { enabled, _ ->
                applied.add(enabled)
                JSONObject("""{"ok":true,"data":{"updated":true}}""")
            },
            saveAutoAccept = { app, enabled ->
                UniSyncPrefs.setAutoAcceptTransfers(app, enabled)
                enabled // Fail the first commit after it has updated the in-memory value.
            }
        )
        model.setAutoAccept(context, false, "test")
        compose.waitUntil(5_000) { compose.runOnIdle { !model.configuringTransfers } }
        assertEquals(listOf(false, true), applied)
        assertTrue(UniSyncPrefs.autoAcceptTransfers(context))
        assertEquals("Couldn't save auto-accept. The previous setting was restored.", model.autoAcceptResult?.error)
    }

    @Test
    fun acknowledgmentBetweenFramesUpdatesTheVisibleSwitch() {
        val context = RuntimeEnvironment.getApplication()
        val prefs = UniSyncPrefsState(context)
        val model = SendFilesModel(configureTransfers = { _, _ ->
            JSONObject("""{"ok":true,"data":{"updated":true}}""")
        })
        compose.setContent {
            viewModel { model }
            val actions = ClipActions(context, rememberCoroutineScope(), SnackbarHostState(), prefs, { true }) { _, _ -> }
            UniSyncTheme(prefs.themeMode, prefs.accent) { SendFilesScreen(prefs, null, actions) }
        }
        val toggle = compose.onNodeWithText("Automatically accept files from my devices")
        toggle.performScrollTo().assertIsOn()
        compose.mainClock.autoAdvance = false
        try {
            toggle.performClick()
            compose.waitUntil(5_000) { compose.runOnIdle { !model.configuringTransfers } }
            assertFalse(UniSyncPrefs.autoAcceptTransfers(context))
        } finally {
            compose.mainClock.autoAdvance = true
        }
        toggle.assertIsOff().assertIsEnabled()
    }

    @Test
    fun autoAcceptWaitsForAckAcrossNavigationAndRejectsNativeFailure() {
        val context = RuntimeEnvironment.getApplication()
        val prefs = UniSyncPrefsState(context)
        val snackbar = SnackbarHostState()
        val visible = mutableStateOf(true)
        val entered = CountDownLatch(1)
        val release = CountDownLatch(1)
        val model = SendFilesModel(configureTransfers = { enabled, _ ->
            if (!enabled) {
                entered.countDown()
                check(release.await(20, TimeUnit.SECONDS))
                JSONObject("""{"ok":true,"data":{"updated":true}}""")
            } else {
                JSONObject("""{"ok":false,"error":"Engine stopped"}""")
            }
        })
        compose.setContent {
            viewModel { model }
            val actions = ClipActions(context, rememberCoroutineScope(), snackbar, prefs, { true }) { _, _ -> }
            UniSyncTheme(prefs.themeMode, prefs.accent) {
                if (visible.value) SendFilesScreen(prefs, null, actions)
            }
        }
        val toggle = compose.onNodeWithText("Automatically accept files from my devices")
        toggle.performScrollTo().performClick()
        try {
            assertTrue(entered.await(5, TimeUnit.SECONDS))
            toggle.assertIsOn().assertIsNotEnabled()
            assertTrue(UniSyncPrefs.autoAcceptTransfers(context))
            compose.runOnIdle { visible.value = false }
            compose.mainClock.advanceTimeByFrame()
            toggle.assertDoesNotExist()
        } finally {
            release.countDown()
        }
        // Preferences can change in memory before commit finishes and the model posts its result.
        compose.waitUntil(5_000) { compose.runOnIdle { !model.configuringTransfers } }
        assertFalse(UniSyncPrefs.autoAcceptTransfers(context))
        compose.runOnIdle { visible.value = true }
        compose.mainClock.advanceTimeByFrame()
        toggle.performScrollTo().assertIsOff().assertIsEnabled().performClick()
        compose.waitUntil(5_000) { compose.runOnIdle { snackbar.currentSnackbarData != null } }
        toggle.assertIsOff().assertIsEnabled()
        assertFalse(UniSyncPrefs.autoAcceptTransfers(context))
        assertEquals("Engine stopped", snackbar.currentSnackbarData?.visuals?.message)
    }

    @Test
    @Config(qualifiers = "w390dp-h2200dp")
    fun incomingCardsKeepSenderTextAndNativeNoticesVerbatim() {
        val context = RuntimeEnvironment.getApplication()
        val prefs = UniSyncPrefsState(context)
        val note = "  First line\nSecond line\nRenamed paths include: draft.txt\nCreated separate folders: Docs  "
        transfers(
            transfer("offer", "For review"),
            transfer("rtl", "مرحبا"),
            transfer("done", note, "completed"),
            transfer("empty", " \n "),
            transfer("missing", null),
            transfer("out", "Outgoing", "completed", "outgoing")
        )
        compose.setContent {
            val actions = ClipActions(context, rememberCoroutineScope(), SnackbarHostState(), prefs, { true }) { _, _ -> }
            UniSyncTheme(prefs.themeMode, prefs.accent) { SendFilesScreen(prefs, null, actions) }
        }
        compose.waitUntil(5_000) { compose.onAllNodesWithText("Sent").fetchSemanticsNodes().isNotEmpty() }
        compose.onNodeWithText("For review").assertExists()
        compose.onNodeWithText("مرحبا").assertWidthIsAtLeast(250.dp)
        val parts = listOf("  First line\nSecond line", "Renamed paths include: draft.txt", "Created separate folders: Docs  ")
        assertEquals(note, parts.joinToString("\n"))
        for (part in parts) {
            compose.onNodeWithText(part).assertExists()
            compose.onNodeWithContentDescription("Note: $part").assertExists()
        }
        compose.onNodeWithContentDescription("Note: For review").assertExists()
        compose.onNodeWithText(" \n ").assertDoesNotExist()
        compose.onNodeWithText("null").assertDoesNotExist()
        compose.onNodeWithText("Outgoing").assertDoesNotExist()
    }

    @Test
    fun unavailableEngineKeepsAutoAcceptUnchangedAndReportsFailure() {
        val context = RuntimeEnvironment.getApplication()
        val prefs = UniSyncPrefsState(context)
        val snackbar = SnackbarHostState()
        compose.setContent {
            val actions = ClipActions(context, rememberCoroutineScope(), snackbar, prefs, { true }) { _, _ -> }
            UniSyncTheme(prefs.themeMode, prefs.accent) { SendFilesScreen(prefs, null, actions) }
        }
        val toggle = compose.onNodeWithText("Automatically accept files from my devices")
        toggle.performScrollTo().assertIsOn().performClick()
        compose.runOnIdle { assertTrue(UniSyncPrefs.autoAcceptTransfers(context)) }
        compose.waitUntil(5_000) { compose.runOnIdle { snackbar.currentSnackbarData != null } }
        toggle.assertIsOn()
        assertTrue(UniSyncPrefs.autoAcceptTransfers(context))
    }

    @Test
    fun transferScreenSelectsIndependentlyAndNeverSubstitutesAnotherDevice() {
        val context = RuntimeEnvironment.getApplication()
        val prefs = UniSyncPrefsState(context)
        val pc = PeerInfo("pc", "Office PC", "windows", false, true, null)
        val mac = PeerInfo("mac", "Laptop", "macos", false, false, null)
        val self = PeerInfo("self", "This phone", "android", true, true, null)
        val peers = mutableStateOf(listOf(self, pc, mac))
        compose.setContent {
            val actions = ClipActions(context, rememberCoroutineScope(), SnackbarHostState(), prefs, { true }) { _, _ -> }
            val status = EngineStatus("self", "This phone", "test", "circle", 1, "", null, peers.value)
            UniSyncTheme(prefs.themeMode, prefs.accent) { SendFilesScreen(prefs, status, actions) }
        }
        compose.onNodeWithText("This phone").assertDoesNotExist()
        compose.onNodeWithText("Select a device to send files").assertIsNotEnabled()
        compose.onNodeWithText("Office PC").performClick()
        compose.onNodeWithText("Laptop").performClick()
        compose.onNodeWithText("Office PC").assertIsOn()
        compose.onNodeWithText("Laptop").assertIsOn()
        compose.onNodeWithText("Choose files for 2 devices").assertExists()
        compose.onNodeWithText("Clear all").performClick()
        compose.onNodeWithText("Office PC").assertIsOff()
        compose.onNodeWithText("Select all").performClick()
        compose.onNodeWithText("Office PC").performClick()
        compose.onNodeWithText("Laptop").assertIsOn()
        compose.onNodeWithText("Choose files for 1 device").assertExists()
        // Device discovery can reorder the rows or report the same peer twice.
        compose.runOnIdle { peers.value = listOf(mac, self, pc, mac) }
        compose.mainClock.advanceTimeByFrame()
        compose.onNodeWithText("Laptop").assertIsOn()
        compose.onNodeWithText("Office PC").assertIsOff()
        compose.onNodeWithText("Choose files for 1 device").assertExists()
        compose.runOnIdle { peers.value = listOf(self, pc) }
        compose.mainClock.advanceTimeByFrame()
        compose.onNodeWithText("Laptop").assertDoesNotExist()
        compose.onNodeWithText("Office PC").assertIsOff()
        compose.onNodeWithText("Select a device to send files").assertIsNotEnabled()
        compose.runOnIdle { peers.value = listOf(self, pc, mac) }
        compose.mainClock.advanceTimeByFrame()
        compose.onNodeWithText("Laptop").assertIsOff()
        compose.onNodeWithText("Select a device to send files").assertIsNotEnabled()
    }
}
