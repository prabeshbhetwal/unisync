package org.unisync.android.ui

import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.test.assertIsOff
import androidx.compose.ui.test.assertIsOn
import androidx.compose.ui.test.junit4.createComposeRule
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.unisync.android.ui.components.SwitchRow

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class SwitchRowTest {
    @get:Rule
    val compose = createComposeRule()

    @Test
    fun theTitleItselfIsTheSwitch() {
        var on by mutableStateOf(false)
        compose.setContent { SwitchRow(title = "Link previews", checked = on, onCheckedChange = { on = it }) }
        compose.onNodeWithText("Link previews").assertIsOff().performClick().assertIsOn()
    }
}
