package org.unisync.android.ui

import android.app.Activity
import android.content.Intent
import android.net.Uri
import android.view.Window
import androidx.activity.compose.LocalActivity
import androidx.compose.material3.SnackbarHostState
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.test.assertIsDisplayed
import androidx.compose.ui.test.assertIsOff
import androidx.compose.ui.test.junit4.StateRestorationTester
import androidx.compose.ui.test.junit4.createComposeRule
import androidx.compose.ui.test.onAllNodesWithText
import androidx.compose.ui.test.onNodeWithContentDescription
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import androidx.compose.ui.test.performSemanticsAction
import androidx.compose.ui.test.performTextInput
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleOwner
import androidx.lifecycle.LifecycleRegistry
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.viewmodel.compose.viewModel
import kotlinx.coroutines.flow.MutableStateFlow
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertSame
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.rules.ExternalResource
import org.junit.rules.RuleChain
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.Config
import org.unisync.android.nativebridge.EngineStatus
import org.unisync.android.nativebridge.UniSyncBridge
import org.unisync.android.service.UniSyncForegroundService
import org.unisync.android.nativebridge.NearbyPairingPrompt
import org.unisync.android.ui.screens.NearbyPairingDialog
import org.unisync.android.ui.screens.TeamsScreen
import org.unisync.android.ui.screens.TeamsScreenModel
import org.unisync.android.ui.screens.qrCameraPermissionMessage
import org.unisync.android.ui.screens.rememberVisiblePairingPrompt
import org.unisync.android.ui.screens.TeamCreation
import org.unisync.android.ui.screens.TeamJoinEntry
import org.unisync.android.ui.screens.teamInviteLink
import org.unisync.android.ui.screens.teamInviteProblem
import org.unisync.android.ui.screens.teamRoleLabel
import org.unisync.android.ui.state.ClipActions
import org.unisync.android.ui.theme.AccentName
import org.unisync.android.ui.theme.UniSyncPrefsState
import org.unisync.android.ui.theme.ThemeMode
import org.unisync.android.ui.theme.UniSyncTheme

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [35], qualifiers = "w411dp-h900dp")
class TeamInviteUiTest {
    private val compose = createComposeRule()
    private val engineStatus: MutableStateFlow<EngineStatus?> by lazy {
        val field = UniSyncBridge::class.java.getDeclaredField("_status").apply { isAccessible = true }
        @Suppress("UNCHECKED_CAST")
        field.get(UniSyncBridge) as MutableStateFlow<EngineStatus?>
    }

    @get:Rule
    val rules: RuleChain = RuleChain.outerRule(object : ExternalResource() {
        private var previous: ((String, String) -> String)? = null
        private var previousStatus: EngineStatus? = null

        override fun before() {
            previousStatus = engineStatus.value
            engineStatus.value = null
            previous = UniSyncBridge.workspaceInvokerForTesting
            UniSyncBridge.workspaceInvokerForTesting = { _, _ -> """{"ok":true,"data":{}}""" }
        }

        override fun after() {
            engineStatus.value = previousStatus
            UniSyncBridge.workspaceInvokerForTesting = previous
        }
    }).around(compose)
    private val inviteLink = "unisync://team/v1/test-payload"

    @Test
    fun teamLinkIsRoutedToAndroidAndPairingLinksAreRejected() {
        val link = "unisync://team/v1/test-payload"
        val context = RuntimeEnvironment.getApplication()
        val intent = Intent(Intent.ACTION_VIEW, Uri.parse(link)).setPackage(context.packageName)
        val activity = context.packageManager.resolveActivity(intent, 0)
        assertEquals(MainActivity::class.java.name, activity?.activityInfo?.name)
        assertEquals(link, teamInviteLink(" \t$link\r\n"))
        assertNull(teamInviteLink("unisync://team/v1/"))
        assertNull(teamInviteLink("unisync://pair/v1/test-payload"))
    }

    @Test
    fun invalidViewIntentsCannotReplaceAQueuedInvite() {
        val model = TeamsScreenModel(RuntimeEnvironment.getApplication())
        val valid = Intent(Intent.ACTION_VIEW, Uri.parse(inviteLink))
        model.receiveInviteIntent(valid, ignoreHistory = false)
        assertNull(valid.data)
        val queued = requireNotNull(model.pendingInvite)
        assertEquals(inviteLink, queued.credential)
        val otherInvite = "unisync://team/v1/ZGlmZmVyZW50"

        listOf(
            "$inviteLink?query=1",
            "$inviteLink#fragment",
            "$inviteLink/extra",
            "$inviteLink=",
            "$inviteLink%00",
            "$inviteLink\u0000",
            "$otherInvite\t",
            " $otherInvite",
            "unisync://team/v1/AB"
        ).forEach { badLink ->
            val invalid = Intent(Intent.ACTION_VIEW, Uri.parse(badLink))
            model.receiveInviteIntent(invalid, ignoreHistory = false)
            assertNull(invalid.data)
            assertSame(queued, model.pendingInvite)
        }
        assertNull(model.joinEntry)
    }

    @Test
    fun inviteStaysQueuedBehindPrivacyCoverUntilContentIsShown() {
        val prefs = UniSyncPrefsState(RuntimeEnvironment.getApplication())
        prefs.updateOnboardingDone(true)
        lateinit var model: TeamsScreenModel
        compose.setContent {
            model = viewModel()
            UniSyncApp(prefs)
        }

        compose.onNodeWithContentDescription("Hide content").performSemanticsAction(SemanticsActions.OnClick) { it() }
        compose.onNodeWithText("Content hidden").assertIsDisplayed()
        compose.runOnIdle { model.receiveInviteIntent(Intent(Intent.ACTION_VIEW, Uri.parse(inviteLink)), false) }
        compose.onNodeWithText("Content hidden").assertIsDisplayed()
        compose.onNodeWithText("Team QR link ready").assertDoesNotExist()
        compose.runOnIdle {
            assertEquals(inviteLink, model.pendingInvite?.credential)
            assertNull(model.joinEntry)
        }
        compose.onNodeWithText("Show content").performSemanticsAction(SemanticsActions.OnClick) { it() }
        compose.onNodeWithText("Team QR link ready").assertIsDisplayed()
        compose.runOnIdle { assertNull(model.pendingInvite) }
    }

    @Test
    fun joinFormConsumesTheInviteOnlyAfterResuming() {
        val owner = object : LifecycleOwner {
            val registry = LifecycleRegistry.createUnsafe(this)
            override val lifecycle: Lifecycle = registry
        }
        owner.registry.currentState = Lifecycle.State.STARTED
        val context = RuntimeEnvironment.getApplication()
        lateinit var model: TeamsScreenModel
        compose.setContent {
            model = viewModel()
            val scope = rememberCoroutineScope()
            val actions = remember {
                ClipActions(context, scope, SnackbarHostState(), UniSyncPrefsState(context), hasWindowFocus = { true }) { _, _ -> }
            }
            CompositionLocalProvider(LocalLifecycleOwner provides owner) {
                UniSyncTheme(themeMode = ThemeMode.LIGHT, accent = AccentName.INDIGO) {
                    TeamsScreen(actions)
                }
            }
        }

        compose.runOnIdle { model.openJoin(TeamJoinEntry.Invite(inviteLink)) }
        compose.onNodeWithText("Team QR link ready").assertDoesNotExist()
        compose.runOnIdle {
            assertEquals(inviteLink, (model.joinEntry as TeamJoinEntry.Invite).credential)
            owner.registry.currentState = Lifecycle.State.RESUMED
        }
        compose.onNodeWithText("Team QR link ready").assertIsDisplayed()
        compose.runOnIdle { assertNull(model.joinEntry) }
    }

    @Test
    fun teamInviteDismissesTheCurrentPairingDialogAndAFreshRequestCanAppear() {
        var pairing by mutableStateOf(NearbyPairingPrompt("first", "Test phone", "android", "", incoming = true))
        var showingInvite by mutableStateOf(false)
        compose.setContent {
            UniSyncTheme(themeMode = ThemeMode.LIGHT, accent = AccentName.INDIGO) {
                rememberVisiblePairingPrompt(pairing, showingInvite)?.let { prompt ->
                    NearbyPairingDialog(prompt, enabled = true, onPair = {}, onDecline = {}, onUseTeams = {})
                }
            }
        }

        compose.onNodeWithText("Pair with Test phone?").assertIsDisplayed()
        compose.runOnIdle { showingInvite = true }
        compose.onNodeWithText("Pair with Test phone?").assertDoesNotExist()
        compose.runOnIdle { showingInvite = false }
        compose.onNodeWithText("Pair with Test phone?").assertDoesNotExist()
        compose.runOnIdle { pairing = pairing.copy(requestId = "second", deviceName = "Other phone") }
        compose.onNodeWithText("Pair with Other phone?").assertIsDisplayed()
    }

    @Test
    fun coldInviteDoesNotOverrideLocalOnboardingChoice() {
        finishOnboardingWithInvite("Use on this phone only", "Start using UniSync")
    }

    @Test
    fun coldInviteDoesNotOverrideDeviceOnboardingChoice() {
        finishOnboardingWithInvite("Sync my own devices", "Open devices")
    }

    @Test
    fun openingMigrationFromOnboardingDiscardsTheHeldInvite() {
        val prefs = UniSyncPrefsState(RuntimeEnvironment.getApplication())
        prefs.updateOnboardingDone(false)
        lateinit var model: TeamsScreenModel
        var opened = false
        compose.setContent {
            model = viewModel()
            UniSyncApp(prefs, profileReady = false, onOpenMigration = { opened = true })
        }

        compose.runOnIdle {
            queueInvite(model)
            assertNotNull(model.pendingInvite)
        }
        clickText("Restore from a backup?")
        compose.runOnIdle { assertTrue(opened) }
        assertNoQueuedJoin(model)
    }

    @Test
    fun codeNotificationDiscardsAnInviteHeldBehindThePrivacyCover() {
        val prefs = onboardedPrefs()
        var requestedTab by mutableStateOf<String?>(null)
        lateinit var model: TeamsScreenModel
        compose.setContent {
            model = viewModel()
            UniSyncApp(prefs, requestedTab = requestedTab, requestedCodeId = "code-id",
                onConsumeRequestedTab = { requestedTab = null })
        }

        clickDescription("Hide content")
        compose.runOnIdle {
            queueInvite(model)
            assertNotNull(model.pendingInvite)
            model.openJoin(TeamJoinEntry.Invite(inviteLink))
            requestedTab = UniSyncForegroundService.TAB_CODES
        }
        compose.onNodeWithText("Content hidden").assertIsDisplayed()
        assertNoQueuedJoin(model)
        clickText("Show content")
        compose.onNodeWithText("Team QR link ready").assertDoesNotExist()
        compose.onNodeWithContentDescription("Hide content").assertIsDisplayed()
    }

    @Test
    fun leavingTeamsDiscardsAnEntryBeforeTheFormCanConsumeIt() {
        val prefs = onboardedPrefs()
        val lifecycle = TestLifecycle(Lifecycle.State.STARTED)
        var requestedTab by mutableStateOf<String?>("teams")
        lateinit var model: TeamsScreenModel
        compose.setContent {
            model = viewModel()
            CompositionLocalProvider(LocalLifecycleOwner provides lifecycle) {
                UniSyncApp(prefs, requestedTab = requestedTab, onConsumeRequestedTab = { requestedTab = null })
            }
        }

        compose.onNodeWithContentDescription("Back").assertIsDisplayed()
        compose.runOnIdle {
            queueInvite(model)
            model.openJoin(TeamJoinEntry.Invite(inviteLink))
        }
        compose.runOnIdle { assertNotNull(model.joinEntry) }
        clickDescription("Back")
        assertNoQueuedJoin(model)
        compose.runOnIdle {
            lifecycle.registry.currentState = Lifecycle.State.RESUMED
            requestedTab = "teams"
        }
        compose.onNodeWithContentDescription("Back").assertIsDisplayed()
        compose.onNodeWithText("Team QR link ready").assertDoesNotExist()
    }

    @Test
    fun stoppingTheAppDiscardsTheHeldInviteAndUnconsumedEntry() {
        val prefs = onboardedPrefs()
        val lifecycle = TestLifecycle(Lifecycle.State.RESUMED)
        lateinit var model: TeamsScreenModel
        compose.setContent {
            model = viewModel()
            CompositionLocalProvider(LocalLifecycleOwner provides lifecycle) { UniSyncApp(prefs) }
        }

        clickDescription("Hide content")
        compose.runOnIdle {
            queueInvite(model)
            model.openJoin(TeamJoinEntry.Invite(inviteLink))
            lifecycle.registry.currentState = Lifecycle.State.STARTED
        }
        compose.runOnIdle {
            assertNotNull(model.pendingInvite)
            assertNotNull(model.joinEntry)
            lifecycle.registry.currentState = Lifecycle.State.CREATED
        }
        assertNoQueuedJoin(model)
        compose.runOnIdle { lifecycle.registry.currentState = Lifecycle.State.RESUMED }
        clickText("Show content")
        compose.onNodeWithText("Team QR link ready").assertDoesNotExist()
    }

    @Test
    fun configurationStopKeepsTheInviteAndPairingSuppressionUntilARealStop() {
        val prefs = onboardedPrefs()
        val lifecycle = TestLifecycle(Lifecycle.State.RESUMED)
        var changingConfiguration = false
        val restoration = StateRestorationTester(compose)
        lateinit var model: TeamsScreenModel
        restoration.setContent {
            model = viewModel()
            val hostWindow = checkNotNull(LocalActivity.current).window
            val activity = remember(hostWindow) {
                object : Activity() {
                    override fun isChangingConfigurations(): Boolean = changingConfiguration
                    override fun getWindow(): Window = hostWindow
                }
            }
            CompositionLocalProvider(
                LocalLifecycleOwner provides lifecycle,
                LocalActivity provides activity
            ) { UniSyncApp(prefs) }
        }

        compose.runOnIdle { queueInvite(model) }
        compose.onNodeWithText("Team QR link ready").assertIsDisplayed()
        compose.runOnIdle {
            lifecycle.registry.currentState = Lifecycle.State.STARTED
            queueInvite(model)
            model.openJoin(TeamJoinEntry.Choose)
        }
        val held = compose.runOnIdle {
            val held = requireNotNull(model.pendingInvite)
            changingConfiguration = true
            lifecycle.registry.currentState = Lifecycle.State.CREATED
            held
        }
        restoration.emulateSavedInstanceStateRestore()
        compose.runOnIdle {
            assertSame(held, model.pendingInvite)
            assertSame(TeamJoinEntry.Choose, model.joinEntry)
            // Preserve the restored route as the sole reason to suppress the late pairing prompt.
            model.clearJoin()
            changingConfiguration = false
            lifecycle.registry.currentState = Lifecycle.State.RESUMED
            publishPairingPrompt("status after configuration change")
        }
        compose.onNodeWithText("Use an invite").assertIsDisplayed()
        compose.onNodeWithText("Pair with Test phone?").assertDoesNotExist()

        compose.runOnIdle {
            lifecycle.registry.currentState = Lifecycle.State.STARTED
            queueInvite(model)
            model.openJoin(TeamJoinEntry.Choose)
            lifecycle.registry.currentState = Lifecycle.State.CREATED
        }
        assertNoQueuedJoin(model)
        compose.runOnIdle {
            lifecycle.registry.currentState = Lifecycle.State.RESUMED
            publishPairingPrompt("status after real stop")
        }
        compose.onNodeWithText("Pair with Test phone?").assertIsDisplayed()
    }

    @Test
    fun failedPersonalPairingDeclineDoesNotCoverNearbyTeamJoin() {
        val prefs = onboardedPrefs()
        publishPairingPrompt("pairing request")
        compose.setContent { UniSyncApp(prefs) }

        compose.onNodeWithText("Pair with Test phone?").assertIsDisplayed()
        clickText("Send to them in a team instead")
        compose.waitUntil(timeoutMillis = 6_000) {
            compose.onAllNodesWithText("Cancel").fetchSemanticsNodes().isNotEmpty()
        }
        compose.onNodeWithText("Cancel").assertIsDisplayed()
        compose.onNodeWithText("Pair with Test phone?").assertDoesNotExist()
        assertEquals("pairing request", engineStatus.value?.nearbyPairing?.requestId)
    }

    @Test
    fun firstStatusSnapshotDoesNotCoverTheAlreadyOpenJoinForm() {
        val prefs = onboardedPrefs()
        lateinit var model: TeamsScreenModel
        compose.setContent {
            model = viewModel()
            UniSyncApp(prefs)
        }

        compose.runOnIdle { queueInvite(model) }
        compose.onNodeWithText("Team QR link ready").assertIsDisplayed()
        assertNoQueuedJoin(model)
        compose.runOnIdle { publishPairingPrompt("late status") }
        compose.onNodeWithText("Team QR link ready").assertIsDisplayed()
        compose.onNodeWithText("Pair with Test phone?").assertDoesNotExist()

        clickDescription("Back")
        compose.onNodeWithText("Pair with Test phone?").assertDoesNotExist()
        compose.runOnIdle { publishPairingPrompt("fresh request") }
        compose.onNodeWithText("Pair with Test phone?").assertIsDisplayed()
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

    private fun finishOnboardingWithInvite(choice: String, finish: String) {
        val prefs = UniSyncPrefsState(RuntimeEnvironment.getApplication())
        prefs.updateOnboardingDone(false)
        lateinit var model: TeamsScreenModel
        compose.setContent {
            model = viewModel()
            UniSyncApp(prefs)
        }

        compose.runOnIdle { queueInvite(model) }
        clickText(choice)
        clickText("Continue")
        clickText(finish)
        assertNoQueuedJoin(model)
        compose.onNodeWithText("Team QR link ready").assertDoesNotExist()
    }

    private fun onboardedPrefs() = UniSyncPrefsState(RuntimeEnvironment.getApplication()).apply {
        updateOnboardingDone(true)
    }

    private fun queueInvite(model: TeamsScreenModel) {
        model.receiveInviteIntent(Intent(Intent.ACTION_VIEW, Uri.parse(inviteLink)), ignoreHistory = false)
    }

    private fun assertNoQueuedJoin(model: TeamsScreenModel) {
        compose.runOnIdle {
            assertNull(model.pendingInvite)
            assertNull(model.joinEntry)
        }
    }

    private fun clickText(label: String) {
        compose.onNodeWithText(label).performSemanticsAction(SemanticsActions.OnClick) { it() }
    }

    private fun clickDescription(label: String) {
        compose.onNodeWithContentDescription(label).performSemanticsAction(SemanticsActions.OnClick) { it() }
    }

    private fun publishPairingPrompt(requestId: String) {
        engineStatus.value = UniSyncBridge.parseEngineStatus(JSONObject()
            .put("device_id", "test-phone")
            .put("nearby_pairing", JSONObject()
                .put("request_id", requestId)
                .put("device_name", "Test phone")
                .put("platform", "android")
                .put("verification_code", "")
                .put("incoming", true)))
    }

    private class TestLifecycle(initial: Lifecycle.State) : LifecycleOwner {
        val registry = LifecycleRegistry.createUnsafe(this).apply { currentState = initial }
        override val lifecycle: Lifecycle = registry
    }

}
