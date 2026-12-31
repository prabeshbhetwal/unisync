package org.unisync.android.ui

import androidx.compose.material3.SnackbarHostState
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.ui.test.assertIsNotEnabled
import androidx.compose.ui.test.junit4.createComposeRule
import androidx.compose.ui.test.onNodeWithContentDescription
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import androidx.compose.ui.test.performScrollTo
import kotlinx.coroutines.runBlocking
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config
import org.unisync.android.testClip
import org.unisync.android.ui.screens.CopiedStackController
import org.unisync.android.ui.screens.CopiedStackScreenBody
import org.unisync.android.ui.screens.StackOps
import org.unisync.android.ui.state.ClipActions
import org.unisync.android.ui.theme.UniSyncPrefsState
import org.unisync.android.ui.theme.UniSyncTheme

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [35], qualifiers = "w390dp-h840dp")
class CopiedStackConfirmationTest {
    @get:Rule val compose = createComposeRule()
    private val clips = listOf(testClip("Sample one", id = "one"), testClip("Sample two", id = "two"))
    private val backend = CopiedStackTest.FakeStackBackendTransport(clips)
    private val controller = CopiedStackController(
        backend, CopiedStackTest.FakeClipboardSink(), CopiedStackTest.FakeHistorySource(clips)
    )

    private fun show() {
        val context = RuntimeEnvironment.getApplication()
        val prefs = UniSyncPrefsState(context)
        compose.setContent {
            val actions = ClipActions(context, rememberCoroutineScope(), SnackbarHostState(), prefs, { true }) { _, _ -> }
            UniSyncTheme(prefs.themeMode, prefs.accent) {
                CopiedStackScreenBody(controller, actions, initialIds = listOf("one", "two"))
            }
        }
        compose.waitForIdle()
    }

    private fun overflow(label: String) {
        compose.onNodeWithContentDescription("More stack actions").performClick()
        compose.onNodeWithText(label).performClick()
    }

    @Test
    fun cancellingClearKeepsQueueAndOverflowConfirmsOnce() {
        show()
        compose.onNodeWithText("Clear").performScrollTo().performClick()
        compose.onNodeWithText("The clips stay in your history.", substring = true).assertExists()
        compose.onNodeWithText("Cancel").performClick()
        assertEquals(2, controller.uiState.value.session.count)
        overflow("Clear stack")
        compose.onNodeWithText("Clear the Copied Stack?").assertExists()
        assertTrue(backend.calls.none { it.first == StackOps.CLEAR })
        compose.onNodeWithText("Clear stack").performClick()
        compose.waitForIdle()
        assertFalse(backend.calls.single { it.first == StackOps.CLEAR }.second.getBoolean("reset_session"))
        compose.onNodeWithContentDescription("More stack actions").performClick()
        compose.onNodeWithText("Clear stack").assertIsNotEnabled()
    }

    @Test
    fun lockAndClearRequiresConfirmationAndLockedResetStillAsks() {
        show()
        overflow("Lock & clear session")
        compose.onNodeWithText("Cancel").performClick()
        overflow("Lock & clear session")
        compose.onNodeWithText("Lock and clear this session?").assertExists()
        assertTrue(backend.calls.none { it.first == StackOps.LOCK })
        compose.onNodeWithText("Lock & clear").performClick()
        compose.waitForIdle()
        val args = backend.calls.single { it.first == StackOps.LOCK }.second
        assertTrue(args.getBoolean("locked") && args.getBoolean("clear"))
        compose.onNodeWithText("Clear & Reset Session").performClick()
        compose.onNodeWithText("Clear and reset").performClick()
        compose.waitForIdle()
        assertTrue(backend.calls.single { it.first == StackOps.CLEAR }.second.getBoolean("reset_session"))
    }

    @Test
    fun confirmationIsDismissedWhenTheQueueChanges() {
        show()
        compose.onNodeWithText("Clear").performScrollTo().performClick()
        compose.onNodeWithText("Clear the Copied Stack?").assertExists()
        compose.runOnIdle { runBlocking { controller.removeEntry(controller.uiState.value.session.entries.first()) } }
        compose.onNodeWithText("Clear the Copied Stack?").assertDoesNotExist()
        assertTrue(backend.calls.none { it.first == StackOps.CLEAR })
    }
}
