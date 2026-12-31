package org.unisync.android

import androidx.compose.material3.SnackbarHostState
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.ui.test.assertIsNotEnabled
import androidx.compose.ui.test.assertIsOff
import androidx.compose.ui.test.assertIsOn
import androidx.compose.ui.test.junit4.createComposeRule
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config
import org.unisync.android.nativebridge.EngineStatus
import org.unisync.android.nativebridge.PeerInfo
import org.unisync.android.ui.screens.SendFilesScreen
import org.unisync.android.ui.state.ClipActions
import org.unisync.android.ui.theme.UniSyncPrefsState
import org.unisync.android.ui.theme.UniSyncTheme

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34], qualifiers = "w390dp-h840dp")
class SendFilesScreenTest {
    @get:Rule val compose = createComposeRule()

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
