package org.unisync.android.ui

import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.test.SemanticsMatcher
import androidx.compose.ui.test.assert
import androidx.compose.ui.test.assertIsDisplayed
import androidx.compose.ui.test.junit4.createComposeRule
import androidx.compose.ui.test.onNodeWithText
import org.junit.Rule
import org.junit.rules.ExternalResource
import org.junit.rules.RuleChain
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.unisync.android.nativebridge.UniSyncBridge
import org.unisync.android.ui.screens.TeamSetupDialog
import org.unisync.android.ui.theme.AccentName
import org.unisync.android.ui.theme.ThemeMode
import org.unisync.android.ui.theme.UniSyncTheme

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [35], qualifiers = "w411dp-h840dp-xxhdpi")
class TeamSetupDialogTest {
    private val compose = createComposeRule()

    @get:Rule
    val rules: RuleChain = RuleChain.outerRule(object : ExternalResource() {
        private var previous: ((String, String) -> String)? = null

        override fun before() {
            previous = UniSyncBridge.workspaceInvokerForTesting
            UniSyncBridge.workspaceInvokerForTesting = { _, _ -> """{"ok":true,"data":{}}""" }
        }

        override fun after() {
            UniSyncBridge.workspaceInvokerForTesting = previous
        }
    }).around(compose)

    @Test
    fun createOrJoinTitleIsAnAccessibilityHeading() {
        compose.setContent {
            UniSyncTheme(themeMode = ThemeMode.LIGHT, accent = AccentName.INDIGO) {
                TeamSetupDialog(onBack = {})
            }
        }

        compose.onNodeWithText("Create or join a team")
            .assertIsDisplayed()
            .assert(SemanticsMatcher.keyIsDefined(SemanticsProperties.Heading))
    }
}
