package org.unisync.android.ui

import androidx.compose.foundation.layout.Column
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.test.assertIsDisplayed
import androidx.compose.ui.test.junit4.createComposeRule
import androidx.compose.ui.test.onNodeWithText
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.unisync.android.ui.screens.ShelfDeviceRolePicker
import org.unisync.android.ui.screens.ShelfDeviceSpaceRole
import org.unisync.android.ui.screens.ShelfSpaceScope
import org.unisync.android.ui.screens.ShelfSpacesInfo
import org.unisync.android.ui.screens.SpacesConfigSheet
import org.unisync.android.ui.theme.AccentName
import org.unisync.android.ui.theme.ThemeMode
import org.unisync.android.ui.theme.UniSyncTheme

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [35], qualifiers = "w411dp-h840dp-xxhdpi")
class SpacesUiTest {
    @get:Rule
    val compose = createComposeRule()

    @Test
    fun shelfCaptureHintUsesLocalRoleOutsideHistoryView() {
        var spaces by mutableStateOf(
            ShelfSpacesInfo(
                enabled = true,
                activeScope = ShelfSpaceScope.WORK,
                effectiveScope = ShelfSpaceScope.WORK,
                deviceRoles = mapOf("phone" to ShelfDeviceSpaceRole.PERSONAL)
            )
        )
        compose.setContent {
            UniSyncTheme(themeMode = ThemeMode.LIGHT, accent = AccentName.INDIGO) {
                SpacesConfigSheet(
                    spaces = spaces,
                    thisDeviceId = "phone",
                    personalDevices = emptyList(),
                    onDismiss = {},
                    onSetSpaces = { _, _, _, _, _, _ -> }
                )
            }
        }

        compose.onNodeWithText("New clips are captured in Personal because of this device’s role.").assertIsDisplayed()
        compose.onNodeWithText("Both spaces").assertIsDisplayed()
        compose.runOnIdle {
            spaces = spaces.copy(
                activeScope = ShelfSpaceScope.PERSONAL,
                effectiveScope = ShelfSpaceScope.PERSONAL,
                deviceRoles = mapOf("phone" to ShelfDeviceSpaceRole.WORK)
            )
        }
        compose.onNodeWithText("New clips are captured in Work because of this device’s role.").assertIsDisplayed()
    }

    @Test
    fun shelfWorkSafeShowsLockedHistoryWithoutScopeChoices() {
        compose.setContent {
            UniSyncTheme(themeMode = ThemeMode.LIGHT, accent = AccentName.INDIGO) {
                SpacesConfigSheet(
                    spaces = ShelfSpacesInfo(enabled = true, workSafe = true, effectiveScope = ShelfSpaceScope.WORK),
                    thisDeviceId = "phone",
                    personalDevices = emptyList(),
                    onDismiss = {},
                    onSetSpaces = { _, _, _, _, _, _ -> }
                )
            }
        }

        compose.onNodeWithText("History view: Work").assertIsDisplayed()
        compose.onNodeWithText("Locked").assertIsDisplayed()
        compose.onNodeWithText("New clips are captured in Work while Work Safe is on.").assertIsDisplayed()
        compose.onNodeWithText("Personal").assertDoesNotExist()
        compose.onNodeWithText("Both spaces").assertDoesNotExist()
    }

    @Test
    fun sharedShelfRolePickerUsesFullLabelsWithoutDual() {
        compose.setContent {
            UniSyncTheme(themeMode = ThemeMode.LIGHT, accent = AccentName.INDIGO) {
                Column {
                    ShelfDeviceRolePicker(ShelfDeviceSpaceRole.DUAL, onSelect = {})
                }
            }
        }

        compose.onNodeWithText("Personal only").assertIsDisplayed()
        compose.onNodeWithText("Work only").assertIsDisplayed()
        compose.onNodeWithText("Both").assertIsDisplayed()
        compose.onNodeWithText("Dual").assertDoesNotExist()
    }
}
