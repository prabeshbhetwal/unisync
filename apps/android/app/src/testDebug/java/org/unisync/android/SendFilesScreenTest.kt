package org.unisync.android

import androidx.compose.material3.SnackbarHostState
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.ui.test.assertIsEnabled
import androidx.compose.ui.test.assertIsNotEnabled
import androidx.compose.ui.test.assertIsOff
import androidx.compose.ui.test.assertIsOn
import androidx.compose.ui.test.junit4.createComposeRule
import androidx.compose.ui.test.onAllNodesWithText
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import androidx.compose.ui.test.performScrollTo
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
import org.unisync.android.nativebridge.EngineStatus
import org.unisync.android.nativebridge.FileTransfer
import org.unisync.android.nativebridge.PeerInfo
import org.unisync.android.ui.screens.SendFilesScreen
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

    @Test
    fun autoAcceptWaitsForAckAcrossNavigationAndRejectsNativeFailure() {
        val context = RuntimeEnvironment.getApplication()
        val prefs = UniSyncPrefsState(context)
        val snackbar = SnackbarHostState()
        val visible = mutableStateOf(true)
        val entered = CountDownLatch(1)
        val release = CountDownLatch(1)
        val model = SendFilesModel(prefs, configureTransfers = { enabled, _ ->
            if (!enabled) {
                entered.countDown()
                check(release.await(20, TimeUnit.SECONDS))
                JSONObject("""{"ok":true,"data":{"updated":true}}""")
            } else {
                JSONObject("""{"ok":false,"error":"Engine stopped"}""")
            }
        })
        compose.setContent {
            val actions = ClipActions(context, rememberCoroutineScope(), snackbar, prefs, { true }) { _, _ -> }
            UniSyncTheme(prefs.themeMode, prefs.accent) {
                if (visible.value) SendFilesScreen(prefs, null, actions, model = model)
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
        compose.waitUntil(5_000) { !model.configuringTransfers }
        assertFalse(UniSyncPrefs.autoAcceptTransfers(context))
        compose.runOnIdle { visible.value = true }
        compose.mainClock.advanceTimeByFrame()
        toggle.performScrollTo().assertIsOff().assertIsEnabled().performClick()
        compose.waitUntil(5_000) { snackbar.currentSnackbarData != null }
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
        val offer = FileTransfer("offer", "incoming", "mac", "Mac", 1, 0, 1, 0, 0,
            "offered", null, "For review", null, emptyList())
        val model = SendFilesModel(prefs, refreshTransfers = {
            listOf(
                offer,
                offer.copy(transferId = "done", status = "completed", note = note),
                offer.copy(transferId = "empty", note = " \n "),
                offer.copy(transferId = "missing", note = null),
                offer.copy(transferId = "out", direction = "outgoing", status = "completed", note = "Outgoing")
            )
        })
        compose.setContent {
            val actions = ClipActions(context, rememberCoroutineScope(), SnackbarHostState(), prefs, { true }) { _, _ -> }
            UniSyncTheme(prefs.themeMode, prefs.accent) { SendFilesScreen(prefs, null, actions, model = model) }
        }
        compose.waitUntil(5_000) { compose.onAllNodesWithText("Sent").fetchSemanticsNodes().isNotEmpty() }
        compose.onNodeWithText("For review").assertExists()
        compose.onNodeWithText(note).assertExists()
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
        compose.waitUntil(5_000) { snackbar.currentSnackbarData != null }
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
