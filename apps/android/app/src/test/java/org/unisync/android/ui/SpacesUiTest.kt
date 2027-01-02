package org.unisync.android.ui

import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.width
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.test.assertIsDisplayed
import androidx.compose.ui.test.assertIsSelected
import androidx.compose.ui.test.junit4.createComposeRule
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import androidx.compose.ui.test.performScrollTo
import androidx.compose.ui.test.performSemanticsAction
import androidx.compose.ui.text.TextLayoutResult
import androidx.compose.ui.unit.dp
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import org.unisync.android.ui.screens.DeviceTabQuickMenuSheet
import org.unisync.android.ui.screens.QuickShelfUiState
import org.unisync.android.ui.screens.ShelfDeviceTab
import org.unisync.android.ui.screens.ShelfPrefs
import org.unisync.android.ui.screens.ShelfResolvedTabs
import org.unisync.android.ui.screens.ShelfDeviceSpaceRole
import org.unisync.android.ui.screens.ShelfSpaceScope
import org.unisync.android.ui.screens.ShelfSpacesInfo
import org.unisync.android.ui.screens.ShelfStateResponse
import org.unisync.android.ui.screens.SpacesConfigSheet
import org.unisync.android.ui.screens.SpacesScopeBanner
import org.unisync.android.ui.screens.TabPreferencesSheet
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

        compose.onNodeWithText("New clipboard clips are captured in Personal because of this device’s role.").assertIsDisplayed()
        compose.onNodeWithText("Both").assertIsDisplayed()
        compose.runOnIdle {
            spaces = spaces.copy(
                activeScope = ShelfSpaceScope.PERSONAL,
                effectiveScope = ShelfSpaceScope.PERSONAL,
                deviceRoles = mapOf("phone" to ShelfDeviceSpaceRole.WORK)
            )
        }
        compose.onNodeWithText("New clipboard clips are captured in Work because of this device’s role.").assertIsDisplayed()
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
        compose.onNodeWithText("New clipboard clips are captured in Work while Work Safe is on.").assertIsDisplayed()
        compose.onNodeWithText("Personal").assertDoesNotExist()
        compose.onNodeWithText("Both").assertDoesNotExist()
    }

    @Test
    fun tabPreferencesUsesCurrentRoleNamesAndLocksRoleChangesInWorkSafe() {
        var workSafe by mutableStateOf(false)
        var change: Pair<String, ShelfDeviceSpaceRole>? = null
        compose.setContent {
            UniSyncTheme(themeMode = ThemeMode.LIGHT, accent = AccentName.INDIGO) {
                TabPreferencesSheet(
                    ui = QuickShelfUiState(
                        state = ShelfStateResponse(
                            localDeviceId = phone.deviceId,
                            devices = listOf(phone),
                            zeroClipDevices = emptyList(),
                            archivedDevices = emptyList(),
                            teamDevices = emptyList(),
                            activeTeamCirclesCount = 0,
                            unreadTeamInboxCount = 0,
                            pinnedCount = 0,
                            totalPersonalClips = 0,
                            spaces = ShelfSpacesInfo(enabled = true, workSafe = workSafe),
                            prefs = ShelfPrefs()
                        ),
                        resolvedTabs = ShelfResolvedTabs(allConfigurableTabs = listOf(phone))
                    ),
                    onDismiss = {},
                    onSetDefaultTab = {},
                    onMoveTab = { _, _ -> },
                    onUpdateDevicePref = {},
                    onSetDeviceSpaceRole = { deviceId, role -> change = deviceId to role },
                    onResetDevice = {},
                    onResetAll = {}
                )
            }
        }

        activateSheetAction("Style")
        assertDeviceRoleChoices()
        activateSheetAction("Work only")
        compose.runOnIdle {
            assertEquals(phone.deviceId to ShelfDeviceSpaceRole.WORK, change)
            workSafe = true
        }
        assertDeviceRolesLocked()
    }

    @Test
    fun deviceQuickMenuUsesCurrentRoleNamesAndLocksRoleChangesInWorkSafe() {
        var workSafe by mutableStateOf(false)
        var change: ShelfDeviceSpaceRole? = null
        compose.setContent {
            UniSyncTheme(themeMode = ThemeMode.LIGHT, accent = AccentName.INDIGO) {
                DeviceTabQuickMenuSheet(
                    device = phone,
                    isDefaultTab = false,
                    spaces = ShelfSpacesInfo(enabled = true, workSafe = workSafe),
                    onDismiss = {},
                    onSaveAlias = {},
                    onSetColorSlot = {},
                    onTogglePin = {},
                    onToggleHide = {},
                    onSetAsDefault = {},
                    onSetSpaceRole = { change = it },
                    onResetDevice = {}
                )
            }
        }

        assertDeviceRoleChoices()
        activateSheetAction("Personal only")
        compose.runOnIdle {
            assertEquals(ShelfDeviceSpaceRole.PERSONAL, change)
            workSafe = true
        }
        assertDeviceRolesLocked()
    }

    @Test
    @GraphicsMode(GraphicsMode.Mode.NATIVE)
    fun quickShelfScopeBannerFitsAllThreeLabelsOnOneLineAt360Dp() {
        var scope by mutableStateOf(ShelfSpaceScope.WORK)
        compose.setContent {
            UniSyncTheme(themeMode = ThemeMode.LIGHT, accent = AccentName.INDIGO) {
                Box(Modifier.width(360.dp)) {
                    SpacesScopeBanner(
                        spaces = ShelfSpacesInfo(enabled = true, effectiveScope = scope),
                        onSelectScope = { scope = it },
                        onToggleWorkSafe = {},
                        onOpenSpacesConfig = {}
                    )
                }
            }
        }

        listOf("Work", "Personal", "Both").forEach { label ->
            val layouts = mutableListOf<TextLayoutResult>()
            compose.onNodeWithText(label, useUnmergedTree = true)
                .assertIsDisplayed()
                .performSemanticsAction(SemanticsActions.GetTextLayoutResult) { it(layouts) }
            val layout = layouts.single()
            assertEquals(label, 1, layout.lineCount)
            assertEquals(label, label.length, layout.getLineEnd(0, visibleEnd = true))
            assertFalse(label, layout.isLineEllipsized(0))
        }
        compose.onNodeWithText("Both").performClick().assertIsSelected()
    }

    private fun activateSheetAction(label: String) {
        compose.onNodeWithText(label)
            .performScrollTo()
            .performSemanticsAction(SemanticsActions.OnClick) { click -> click() }
    }

    private fun assertDeviceRoleChoices() {
        compose.onNodeWithText("Personal only").performScrollTo().assertIsDisplayed()
        compose.onNodeWithText("Work only").performScrollTo().assertIsDisplayed()
        compose.onNodeWithText("Both").performScrollTo().assertIsDisplayed().assertIsSelected()
        compose.onNodeWithText("Dual").assertDoesNotExist()
    }

    private fun assertDeviceRolesLocked() {
        compose.onNodeWithText("Turn off Work Safe before changing Space settings.")
            .performScrollTo()
            .assertIsDisplayed()
        compose.onNodeWithText("Personal only").assertDoesNotExist()
        compose.onNodeWithText("Work only").assertDoesNotExist()
        compose.onNodeWithText("Both").assertDoesNotExist()
    }

    private val phone = ShelfDeviceTab(deviceId = "phone", displayName = "Phone", rawDeviceName = "Phone")
}
