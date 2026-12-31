package org.unisync.android.ui

import androidx.activity.ComponentDialog
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.test.SemanticsMatcher
import androidx.compose.ui.test.junit4.createComposeRule
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import androidx.compose.ui.test.performSemanticsAction
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.rules.ExternalResource
import org.junit.rules.RuleChain
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.shadows.ShadowDialog
import org.unisync.android.nativebridge.OtpInfo
import org.unisync.android.nativebridge.PasteItem
import org.unisync.android.nativebridge.UniSyncBridge
import org.unisync.android.testClip
import org.unisync.android.ui.components.ClipDetailSheet
import org.unisync.android.ui.components.OtpClipCard
import java.util.concurrent.ConcurrentHashMap

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [35], qualifiers = "w411dp-h900dp")
class CodeConfirmationTest {
    private val compose = createComposeRule()
    private val loadedSpaces = ConcurrentHashMap.newKeySet<String>()

    // Keep the workspace stub alive through disposal of the sheet's IO coroutine.
    @get:Rule
    val rules: RuleChain = RuleChain.outerRule(object : ExternalResource() {
        override fun before() {
            UniSyncBridge.workspaceInvokerForTesting = { op, args ->
                if (op == "spaces.item") loadedSpaces.add(JSONObject(args).getString("item_id"))
                """{"ok":true,"data":{"enabled":false}}"""
            }
        }

        override fun after() {
            UniSyncBridge.workspaceInvokerForTesting = null
        }
    }).around(compose)

    private val calls = mutableListOf<String>()
    private val code = testClip("123456", copiedMs = 1_000L).copy(
        expiresAtMs = 181_000L,
        otpInfo = OtpInfo(code = "123456", normalizedCode = "123456")
    )

    @Test
    fun cardCopyAndTalkBackCopyUseOnlyTheCopyCallback() {
        showCard()
        compose.onNodeWithText("Copy and delete").assertDoesNotExist()
        assertTrue("Copy and delete" !in cardActions().map { it.label })

        compose.onNodeWithText("Copy code").performClick()
        runCardAction("Copy code")

        assertCalls("copy", "copy")
    }

    @Test
    fun cardCopyAndDeleteNeedsConfirmationThroughTapAndTalkBack() {
        showCard()
        compose.onNodeWithText("More actions").performClick()
        compose.onNodeWithText("Copy and delete").performClick()
        compose.onNodeWithText("Copy and delete this code?").assertExists()
        assertCalls()

        pressDialogBack()
        compose.onNodeWithText("Copy and delete this code?").assertDoesNotExist()
        assertCalls()

        runCardAction("Copy and delete")
        compose.onNodeWithText("Copy and delete this code?").assertExists()
        assertCalls()
        compose.onNodeWithText("Copy and delete code").performClick()
        assertCalls("copy-and-delete")
    }

    @Test
    fun cardWithoutCopyAndDeleteCallbackCannotFallBackToBurn() {
        showCard(canCopyAndDelete = false)
        runCardAction("More actions")
        compose.onNodeWithText("Copy and delete").assertDoesNotExist()
        assertTrue("Copy and delete" !in cardActions().map { it.label })
        compose.onNodeWithText("Copy code").performClick()
        assertCalls("copy")
    }

    @Test
    fun codeDetailSeparatesLabelRemovalAndOptInFromConfirmedDeletion() {
        compose.setContent { Detail(code, deleteCodeAfterCopy = true) }
        compose.waitUntil(5_000) { code.id in loadedSpaces }
        compose.onNodeWithText("Delete clip").assertDoesNotExist()
        compose.onNodeWithText("Your settings delete this code after copying.").assertExists()

        activate("Copy and delete")
        compose.onNodeWithText("Copy and delete this code?").assertExists()
        activate("Cancel")
        assertCalls()
        activate("Delete code")
        activate("Cancel")
        compose.onNodeWithText("Delete this code?").assertDoesNotExist()
        assertCalls()

        activate("Remove code label")
        assertCalls()
        activate("Remove label")
        assertCalls("remove-label")

        activate("Delete code")
        assertCalls("remove-label")
        activate("Delete permanently")
        assertCalls("remove-label", "burn")
    }

    @Test
    fun detailKeepsTheCorrectDeletePathForOrdinaryAndDurableCodeClips() {
        var item by mutableStateOf(testClip("Synthetic clip"))
        compose.setContent { Detail(item) }
        compose.waitUntil(5_000) { item.id in loadedSpaces }
        activate("Delete clip")
        assertCalls("delete-clip")

        compose.runOnIdle { item = code.copy(id = "durable-code", expiresAtMs = null) }
        compose.waitForIdle()
        compose.waitUntil(5_000) { item.id in loadedSpaces }
        compose.onNodeWithText("Delete code").assertDoesNotExist()
        activate("Delete clip")
        assertCalls("delete-clip", "delete-clip")
    }

    private fun showCard(canCopyAndDelete: Boolean = true) {
        var expanded by mutableStateOf(false)
        compose.setContent {
            OtpClipCard(
                item = code,
                thisDeviceId = null,
                nowMs = 1_000L,
                maskByDefault = true,
                onCopyOtp = { calls += "copy" },
                onOpenDetail = {},
                onCopyAndBurnOtp = if (canCopyAndDelete) ({ calls += "copy-and-delete" }) else null,
                expanded = expanded,
                onToggleExpand = { expanded = !expanded }
            )
        }
    }

    @Composable
    private fun Detail(item: PasteItem, deleteCodeAfterCopy: Boolean = false) {
        ClipDetailSheet(
            item = item,
            thisDeviceId = null,
            onDismiss = { calls += "dismiss-sheet" },
            onCopy = { calls += "copy" },
            onCopyPlain = {},
            onShare = {},
            onOpen = {},
            onSave = {},
            onTogglePin = {},
            onDelete = { calls += "delete-clip" },
            onSaveEdit = { false },
            onUpdateTags = {},
            onViewImage = {},
            attachmentRequest = null,
            onRequestAttachment = {},
            onCopyValue = {},
            onBurnOtp = { calls += "burn" },
            onDismissOtp = { calls += "remove-label" },
            maskCodes = true,
            deleteCodeAfterCopy = deleteCodeAfterCopy
        )
    }

    private fun cardNode() = compose.onNode(SemanticsMatcher.keyIsDefined(SemanticsActions.CustomActions))

    private fun cardActions() = cardNode().fetchSemanticsNode().config[SemanticsActions.CustomActions]

    private fun runCardAction(label: String) {
        val action = cardActions().single { it.label == label }
        compose.runOnIdle { assertTrue(action.action()) }
    }

    private fun activate(label: String) {
        compose.onNodeWithText(label).performSemanticsAction(SemanticsActions.OnClick) { action ->
            assertTrue(action())
        }
    }

    private fun pressDialogBack() {
        compose.runOnIdle {
            (ShadowDialog.getLatestDialog() as ComponentDialog).onBackPressedDispatcher.onBackPressed()
        }
    }

    private fun assertCalls(vararg expected: String) {
        compose.runOnIdle { assertEquals(expected.toList(), calls) }
    }
}
