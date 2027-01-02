package org.unisync.android.ui

import android.content.Intent
import android.net.Uri
import androidx.compose.ui.test.assertIsOff
import androidx.compose.ui.test.junit4.StateRestorationTester
import androidx.compose.ui.test.junit4.createComposeRule
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import androidx.compose.ui.test.performTextInput
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config
import org.unisync.android.ui.screens.qrCameraPermissionMessage
import org.unisync.android.ui.screens.TeamCreation
import org.unisync.android.ui.screens.TeamJoinEntry
import org.unisync.android.ui.screens.teamInviteLink
import org.unisync.android.ui.screens.teamInviteProblem
import org.unisync.android.ui.screens.teamRoleLabel
import org.unisync.android.ui.theme.AccentName
import org.unisync.android.ui.theme.ThemeMode
import org.unisync.android.ui.theme.UniSyncTheme

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [35], qualifiers = "w411dp-h900dp")
class TeamInviteUiTest {
    @get:Rule val compose = createComposeRule()

    @Test
    fun teamLinkIsRoutedToAndroidAndPairingLinksAreRejected() {
        val link = "unisync://team/v1/test-payload"
        val context = RuntimeEnvironment.getApplication()
        val intent = Intent(Intent.ACTION_VIEW, Uri.parse(link)).setPackage(context.packageName)
        val activity = context.packageManager.resolveActivity(intent, 0)
        assertEquals(MainActivity::class.java.name, activity?.activityInfo?.name)
        assertEquals(link, teamInviteLink(" $link "))
        assertNull(teamInviteLink("unisync://team/v1/"))
        assertNull(teamInviteLink("unisync://pair/v1/test-payload"))
    }

    @Test
    fun joinExplainsInvalidOrMissingRoomButAcceptsPlainDigits() {
        assertNotNull(teamInviteProblem("", hasRoom = true))
        assertNotNull(teamInviteProblem("12345", hasRoom = true))
        assertNotNull(teamInviteProblem("123456", hasRoom = false))
        assertNull(teamInviteProblem("123456", hasRoom = true))
        assertNull(teamInviteProblem("unisync://team/v1/test-payload", hasRoom = false))
    }

    @Test
    fun cameraPermissionDenialNamesTheCorrectPasteDestination() {
        assertTrue(qrCameraPermissionMessage(teamInvite = true, denied = true).contains("Join team"))
        assertTrue(qrCameraPermissionMessage(teamInvite = false, denied = true).contains("Devices"))
    }

    @Test
    fun createDraftRestoresNameAndAdvancedSwitchesHaveLabels() {
        val restoration = StateRestorationTester(compose)
        restoration.setContent {
            UniSyncTheme(themeMode = ThemeMode.LIGHT, accent = AccentName.INDIGO) {
                TeamCreation(enabled = true) {}
            }
        }

        compose.onNodeWithText("Team name").performTextInput("Example team")
        compose.onNodeWithText("Hide team and owner names on the network").assertDoesNotExist()
        compose.onNodeWithText("Advanced").performClick()
        compose.onNodeWithText("Hide team and owner names on the network").assertIsOff()
        compose.onNodeWithText("Also allow connections over a private network").assertIsOff()

        restoration.emulateSavedInstanceStateRestore()
        compose.onNodeWithText("Example team").assertExists()
        compose.onNodeWithText("Also allow connections over a private network").assertIsOff()
    }

    @Test
    fun wireRolesUseTheOwnerLabelInTheUi() {
        assertEquals("Owner", teamRoleLabel("Host"))
        assertEquals("Co-owner", teamRoleLabel("Co-host"))
        assertEquals("Member", teamRoleLabel("Member"))
    }

    @Test
    fun pairingHandoffMatchesNameAndPlatformForReview() {
        val suggested = TeamJoinEntry.NearbyDevice("Pixel", "android")
        assertTrue(suggested.matches("Pixel", "Android"))
        assertFalse(suggested.matches("Pixel", "windows"))
        assertFalse(suggested.matches("Another phone", "android"))
    }
}
