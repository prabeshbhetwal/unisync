package org.unisync.android.ui

import android.animation.ValueAnimator
import android.app.Activity
import android.content.Intent
import androidx.activity.compose.BackHandler
import androidx.activity.compose.LocalActivity
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.animation.AnimatedContent
import androidx.compose.animation.Crossfade
import androidx.compose.animation.animateColorAsState
import androidx.compose.animation.core.tween
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.togetherWith
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.calculateEndPadding
import androidx.compose.foundation.layout.calculateStartPadding
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.WindowInsetsSides
import androidx.compose.foundation.layout.consumeWindowInsets
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.displayCutout
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.mandatorySystemGestures
import androidx.compose.foundation.layout.navigationBars
import androidx.compose.foundation.layout.only
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.statusBars
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.layout.union
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Snackbar
import androidx.compose.material3.SnackbarHost
import androidx.compose.material3.SnackbarHostState
import androidx.compose.material3.SnackbarResult
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.derivedStateOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.compose.currentStateAsState
import androidx.lifecycle.repeatOnLifecycle
import androidx.compose.runtime.mutableLongStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.saveable.rememberSaveableStateHolder
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.platform.LocalLayoutDirection
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LifecycleEventEffect
import androidx.lifecycle.viewmodel.compose.viewModel
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.unisync.android.clipboard.LocalAttachment
import org.unisync.android.clipboard.canReadNewScreenshots
import org.unisync.android.clipboard.saveAttachment
import org.unisync.android.nativebridge.OtpConfig
import org.unisync.android.nativebridge.PasteItem
import org.unisync.android.nativebridge.UniSyncBridge
import org.unisync.android.nativebridge.UpdateCheckInfo
import org.unisync.android.ui.components.asHeading
import org.unisync.android.ui.screens.NearbyPairingDialog
import org.unisync.android.ui.screens.rememberVisiblePairingPrompt
import org.unisync.android.ui.theme.UniSyncPrefs
import org.unisync.android.otp.OtpCaptureCoordinator
import org.unisync.android.service.UniSyncForegroundService
import org.unisync.android.ui.components.ClipDeletion
import org.unisync.android.ui.components.ClipDragGhost
import org.unisync.android.ui.components.DockNavigationLogic
import org.unisync.android.ui.components.DockTab
import org.unisync.android.ui.components.DropTargetsDock
import org.unisync.android.ui.components.E2eeStatusChip
import org.unisync.android.ui.components.FloatingDock
import org.unisync.android.ui.components.FloatingNavRail
import org.unisync.android.ui.components.LocalDockBackdrop
import org.unisync.android.ui.components.LocalDockInset
import org.unisync.android.ui.components.dockClearance
import org.unisync.android.ui.components.rememberDockBackdrop
import org.unisync.android.ui.components.UniSyncIconButton
import org.unisync.android.ui.components.UniSyncIcons
import org.unisync.android.ui.components.UniSyncMark
import org.unisync.android.ui.screens.CaptureScreen
import org.unisync.android.ui.screens.CircleScreen
import org.unisync.android.ui.screens.ClipboardHistory
import org.unisync.android.ui.screens.ClipboardScreen
import org.unisync.android.ui.screens.CopiedStackCodec
import org.unisync.android.ui.screens.InAppShare
import org.unisync.android.ui.screens.OnboardingScreen
import org.unisync.android.ui.screens.TeamJoinEntry
import org.unisync.android.ui.screens.TeamsScreenModel
import org.unisync.android.ui.screens.SelectionActionDock
import org.unisync.android.ui.screens.SendFilesScreen
import org.unisync.android.ui.screens.SettingsScreen
import org.unisync.android.ui.screens.StackOps
import org.unisync.android.ui.state.ClipActions
import org.unisync.android.ui.state.ClipDropState
import org.unisync.android.ui.state.ClipFilter
import org.unisync.android.ui.state.DropTarget
import org.unisync.android.ui.state.DropTargetKind
import org.unisync.android.ui.state.FileAction
import org.unisync.android.ui.state.DELETE_UNDO_LABEL
import org.unisync.android.ui.state.PendingDeletes
import org.unisync.android.ui.state.UniSyncHaptics
import org.unisync.android.ui.state.buildE2eeChip
import org.unisync.android.ui.state.copyTogether
import org.unisync.android.ui.state.deleteTogether
import org.unisync.android.ui.state.kind
import org.unisync.android.ui.state.pinTogether
import org.unisync.android.ui.state.showClipResult
import org.unisync.android.ui.theme.UniSyncPrefsState
import org.unisync.android.ui.theme.UniSyncSpacing
import org.unisync.android.ui.theme.UniSyncTheme

internal fun UpdateCheckInfo.shouldPrompt(dismissedVersion: String?): Boolean =
    updateAvailable && latestVersion.isNotBlank() && currentVersion != latestVersion && latestVersion != dismissedVersion

/** Capture retains its deep link and is also available in Settings. */
enum class AppTab(val label: String) {
    CLIPBOARD("Clips"),
    SEND("Transfers"),
    CIRCLE("Devices"),
    TEAMS("Teams"),
    SETTINGS("Settings"),
    CAPTURE("Capture");

    val selectedIcon: ImageVector
        get() = when (this) {
            CLIPBOARD -> UniSyncIcons.Clipboard
            SEND -> UniSyncIcons.Transfers
            TEAMS -> UniSyncIcons.Teams
            CIRCLE -> UniSyncIcons.Circle
            CAPTURE -> UniSyncIcons.Capture
            SETTINGS -> UniSyncIcons.Settings
        }

    val unselectedIcon: ImageVector
        get() = when (this) {
            CLIPBOARD -> UniSyncIcons.ClipboardOutlined
            SEND -> UniSyncIcons.TransfersOutlined
            TEAMS -> UniSyncIcons.TeamsOutlined
            CIRCLE -> UniSyncIcons.CircleOutlined
            CAPTURE -> UniSyncIcons.CaptureOutlined
            SETTINGS -> UniSyncIcons.SettingsOutlined
        }
}

/**
 * PRO-86 Wave 2 — maps the current screen onto the floating dock selection.
 * Circle and the removed Teams junk drawer are reachable from the Quick Shelf,
 * so they highlight no dock tab.
 */
internal fun topBarTitle(tab: AppTab): String = when (tab) {
    AppTab.CIRCLE -> "Devices"
    AppTab.TEAMS -> "Team"
    else -> "UniSync"
}

internal fun dockTabFor(tab: AppTab, filter: ClipFilter): DockTab? = when (tab) {
    AppTab.CLIPBOARD -> if (filter == ClipFilter.CODES) DockTab.CODES else DockTab.CLIPS
    AppTab.SEND -> DockTab.TRANSFERS
    AppTab.SETTINGS, AppTab.CAPTURE -> DockTab.SETTINGS
    AppTab.CIRCLE, AppTab.TEAMS -> null
}

internal enum class BottomDockMode { NONE, NAVIGATION, SELECTION, DROP_TARGETS }

internal fun resolveBottomDockMode(
    dragging: Boolean,
    selecting: Boolean,
    useRail: Boolean
): BottomDockMode = when {
    dragging -> BottomDockMode.DROP_TARGETS
    selecting -> BottomDockMode.SELECTION
    !useRail -> BottomDockMode.NAVIGATION
    else -> BottomDockMode.NONE
}

internal data class RequestedTabRoute(
    val tab: AppTab,
    val workspacePage: WorkspacePage? = null,
    val openCodes: Boolean = false,
    val openScanner: Boolean = false
)

internal fun resolveRequestedTab(requestedTab: String?): RequestedTabRoute? = when (requestedTab) {
    "shelf" -> RequestedTabRoute(AppTab.CLIPBOARD, workspacePage = WorkspacePage.SHELF)
    "inbox", "team_inbox" -> RequestedTabRoute(AppTab.CLIPBOARD, workspacePage = WorkspacePage.INBOX)
    "stack" -> RequestedTabRoute(AppTab.CLIPBOARD, workspacePage = WorkspacePage.STACK)
    "teams", "team_members" -> RequestedTabRoute(AppTab.CLIPBOARD, workspacePage = WorkspacePage.MEMBERS)
    "dispatch", "team_dispatch" -> RequestedTabRoute(AppTab.CLIPBOARD, workspacePage = WorkspacePage.DISPATCH)
    UniSyncForegroundService.TAB_CAPTURE -> RequestedTabRoute(AppTab.CAPTURE)
    UniSyncForegroundService.TAB_SEND -> RequestedTabRoute(AppTab.SEND)
    UniSyncForegroundService.TAB_CIRCLE -> RequestedTabRoute(AppTab.CIRCLE)
    UniSyncForegroundService.TAB_CODES -> RequestedTabRoute(AppTab.CLIPBOARD, openCodes = true)
    "scan" -> RequestedTabRoute(AppTab.CIRCLE, openScanner = true)
    else -> null
}

/** Root composable: theme + onboarding gate + floating-dock scaffold. */
@Composable
fun UniSyncApp(
    prefs: UniSyncPrefsState,
    profileReady: Boolean = true,
    requestedTab: String? = null,
    requestedCodeId: String? = null,
    onConsumeRequestedTab: () -> Unit = {},
    onEnsureProfile: () -> Unit = {},
    onOpenMigration: (() -> Unit)? = null
) {
    UniSyncTheme(themeMode = prefs.themeMode, accent = prefs.accent) {
        var tabOrdinal by rememberSaveable { mutableIntStateOf(AppTab.CLIPBOARD.ordinal) }
        var openCodesRequested by remember { mutableStateOf(false) }
        var openCodeItemId by rememberSaveable { mutableStateOf<String?>(null) }
        var scannerRequested by remember { mutableStateOf(false) }
        var workspaceRequest by rememberSaveable { mutableStateOf<WorkspacePage?>(null) }
        var deepLinkNonce by rememberSaveable { mutableIntStateOf(0) }
        var contentHidden by rememberSaveable { mutableStateOf(false) }
        val teams = viewModel<TeamsScreenModel>()
        val pendingInvite = teams.pendingInvite
        var teamJoinRouteActive by rememberSaveable { mutableStateOf(false) }
        val requestedRoute = resolveRequestedTab(requestedTab)
        val activity = LocalActivity.current
        val activityLifecycle = LocalLifecycleOwner.current.lifecycle
        val lifecycleState by activityLifecycle.currentStateAsState()

        fun clearTeamJoin() {
            teams.clearJoin()
            if (teamJoinRouteActive && workspaceRequest == WorkspacePage.MEMBERS) {
                workspaceRequest = null
            }
            teamJoinRouteActive = false
        }

        LifecycleEventEffect(Lifecycle.Event.ON_STOP) {
            if (activity?.isChangingConfigurations != true) clearTeamJoin()
        }

        fun openTeamJoin(entry: TeamJoinEntry) {
            teams.openJoin(entry)
            teamJoinRouteActive = true
            tabOrdinal = AppTab.CLIPBOARD.ordinal
            workspaceRequest = WorkspacePage.MEMBERS
            deepLinkNonce++
        }

        LaunchedEffect(profileReady, prefs.onboardingDone, contentHidden, lifecycleState, pendingInvite, requestedRoute) {
            if (profileReady && prefs.onboardingDone && !contentHidden && requestedRoute == null &&
                activityLifecycle.currentState == Lifecycle.State.RESUMED &&
                pendingInvite != null && teams.takePendingInvite(pendingInvite)
            ) {
                openTeamJoin(pendingInvite)
            }
        }

        LaunchedEffect(requestedTab, requestedCodeId) {
            val route = requestedRoute ?: return@LaunchedEffect
            clearTeamJoin()
            tabOrdinal = route.tab.ordinal
            workspaceRequest = route.workspacePage
            if (route.openCodes) {
                openCodeItemId = requestedCodeId
                openCodesRequested = true
            }
            scannerRequested = route.openScanner
            deepLinkNonce++
            onConsumeRequestedTab()
        }

        if (!profileReady || !prefs.onboardingDone) {
            OnboardingScreen(
                prefs = prefs,
                onStartLocal = {
                    clearTeamJoin()
                    onEnsureProfile()
                    tabOrdinal = AppTab.CLIPBOARD.ordinal
                    prefs.updateOnboardingDone(true)
                },
                onTeams = {
                    onEnsureProfile()
                    tabOrdinal = AppTab.CLIPBOARD.ordinal
                    workspaceRequest = WorkspacePage.MEMBERS
                    prefs.updateOnboardingDone(true)
                },
                onPairDevice = {
                    clearTeamJoin()
                    onEnsureProfile()
                    tabOrdinal = AppTab.CIRCLE.ordinal
                    prefs.updateOnboardingDone(true)
                },
                onOpenMigration = onOpenMigration?.let { openMigration ->
                    {
                        clearTeamJoin()
                        openMigration()
                    }
                }
            )
        } else {
            if (contentHidden) {
                HiddenWorkspace { contentHidden = false }
            } else MainScaffold(
                prefs = prefs,
                hideContent = { contentHidden = true },
                workspaceRequest = workspaceRequest,
                deepLinkNonce = deepLinkNonce,
                consumeWorkspaceRequest = { workspaceRequest = null },
                openTeamJoin = ::openTeamJoin,
                teamInviteInFlight = pendingInvite != null || teams.joinEntry != null,
                teamJoinRouteActive = teamJoinRouteActive,
                onCompetingNavigation = ::clearTeamJoin,
                tab = AppTab.entries[tabOrdinal.coerceIn(0, AppTab.entries.size - 1)],
                onTabChange = {
                    clearTeamJoin()
                    tabOrdinal = it.ordinal
                },
                openCodesRequested = openCodesRequested,
                onConsumeOpenCodes = { openCodesRequested = false },
                notificationCodeId = openCodeItemId,
                onConsumeNotificationCode = { openCodeItemId = null },
                scannerRequested = scannerRequested,
                onConsumeScanner = { scannerRequested = false }
            )
        }
    }
}

@Composable
private fun MainScaffold(
    prefs: UniSyncPrefsState,
    hideContent: () -> Unit,
    workspaceRequest: WorkspacePage?,
    deepLinkNonce: Int,
    consumeWorkspaceRequest: () -> Unit,
    openTeamJoin: (TeamJoinEntry) -> Unit,
    teamInviteInFlight: Boolean,
    teamJoinRouteActive: Boolean,
    onCompetingNavigation: () -> Unit,
    tab: AppTab,
    onTabChange: (AppTab) -> Unit,
    openCodesRequested: Boolean = false,
    onConsumeOpenCodes: () -> Unit = {},
    notificationCodeId: String? = null,
    onConsumeNotificationCode: () -> Unit = {},
    scannerRequested: Boolean = false,
    onConsumeScanner: () -> Unit = {}
) {
    val c = UniSyncTheme.colors
    val context = LocalContext.current
    val view = LocalView.current
    val scope = rememberCoroutineScope()
    val snackbar = remember { SnackbarHostState() }
    var toSave by rememberSaveable { mutableStateOf<String?>(null) }
    var fileChoices by remember { mutableStateOf<List<LocalAttachment>>(emptyList()) }
    var choiceAction by remember { mutableStateOf(FileAction.OPEN) }
    var showShelf by remember { mutableStateOf(false) }
    val share = viewModel<InAppShare>()
    val dropState = share.selection
    DisposableEffect(dropState) {
        onDispose { dropState.endDrag() }
    }

    val clipboardListState = rememberLazyListState()
    val sendListState = rememberLazyListState()
    val circleListState = rememberLazyListState()
    val captureListState = rememberLazyListState()
    val teamsListState = rememberLazyListState()
    var page by rememberSaveable(tab) { mutableStateOf<WorkspacePage?>(null) }
    var sourceId by rememberSaveable(tab) { mutableStateOf<String?>(null) }
    var handledDeepLinkNonce by rememberSaveable { mutableIntStateOf(0) }
    var summary by remember { mutableStateOf(WorkspaceSummary()) }

    fun navigateToPage(target: WorkspacePage?, source: String? = null) {
        onCompetingNavigation()
        sourceId = source
        page = target
    }

    LaunchedEffect(deepLinkNonce, workspaceRequest) {
        if (workspaceRequest != null) {
            showShelf = false
            dropState.clear()
            sourceId = null
            page = workspaceRequest
            handledDeepLinkNonce = deepLinkNonce
            consumeWorkspaceRequest()
        } else if (deepLinkNonce != handledDeepLinkNonce) {
            showShelf = false
            dropState.clear()
            sourceId = null
            page = null
            handledDeepLinkNonce = deepLinkNonce
        }
    }
    val settingsListState = rememberLazyListState()

    fun listStateFor(target: AppTab): LazyListState = when (target) {
        AppTab.CLIPBOARD -> clipboardListState
        AppTab.SEND -> sendListState
        AppTab.CIRCLE -> circleListState
        AppTab.TEAMS -> teamsListState
        AppTab.CAPTURE -> captureListState
        AppTab.SETTINGS -> settingsListState
    }

    val activeListState = listStateFor(tab)
    val isScrolled by remember(activeListState) {
        derivedStateOf {
            activeListState.firstVisibleItemIndex > 0 || activeListState.firstVisibleItemScrollOffset > 0
        }
    }

    val savePicker = rememberLauncherForActivityResult(ActivityResultContracts.StartActivityForResult()) { result ->
        val path = toSave
        toSave = null
        if (result.resultCode == Activity.RESULT_OK && path != null) {
            result.data?.data?.let { target ->
                scope.launch {
                    val saved = context.saveAttachment(path, target)
                    if (saved) UniSyncHaptics.confirm(view) else UniSyncHaptics.reject(view)
                    snackbar.showClipResult(if (saved) "File saved" else "Couldn't save this file")
                }
            }
        }
    }

    fun chooseDestination(file: LocalAttachment) {
        toSave = file.source
        try {
            savePicker.launch(Intent(Intent.ACTION_CREATE_DOCUMENT).apply {
                addCategory(Intent.CATEGORY_OPENABLE)
                type = file.mimeType
                putExtra(Intent.EXTRA_TITLE, file.file.name)
            })
        } catch (e: Exception) {
            toSave = null
            throw e
        }
    }

    var nowMs by remember { mutableLongStateOf(System.currentTimeMillis()) }

    val actions = remember(context, view, scope, snackbar, prefs, savePicker) {
        ClipActions(
            context = context,
            scope = scope,
            snackbar = snackbar,
            prefs = prefs,
            hasWindowFocus = view::hasWindowFocus,
            hapticConfirm = { UniSyncHaptics.confirm(view) },
            hapticReject = { UniSyncHaptics.reject(view) },
            // promoteItem bumps stateVersion. Let the scoped query re-order only matching items.
            onItemPromoted = { nowMs = System.currentTimeMillis() }
        ) { files, action ->
            if (files.size == 1 && action == FileAction.SAVE) chooseDestination(files.first())
            else {
                fileChoices = files
                choiceAction = action
            }
        }
    }

    val clipScope = summary.clipScope
    val localOnly = prefs.localOnlyDeletes
    val deletion = remember(actions, tab, page, summary.space, clipScope, localOnly) {
        ClipDeletion(prefs, isCurrent = { summary.clipScope == clipScope && prefs.localOnlyDeletes == localOnly }) { clips, confirmed, onRemoved ->
            actions.deleteTogether(clips, confirmed, clipScope, onRemoved) { summary.clipScope }
            clips.filter { it.id in dropState.selectedIds }.forEach { dropState.toggle(it.id) }
            if (dropState.selectionArmed && dropState.selectedIds.isEmpty()) dropState.clear()
        }
    }

    if (fileChoices.isNotEmpty()) {
        AlertDialog(
            onDismissRequest = { fileChoices = emptyList() },
            containerColor = c.surface.floating,
            titleContentColor = c.text.primary,
            textContentColor = c.text.secondary,
            shape = RoundedCornerShape(16.dp),
            title = { Text(if (choiceAction == FileAction.SAVE) "Choose a file to save" else "Choose a file to open") },
            text = {
                LazyColumn(modifier = Modifier.heightIn(max = 360.dp)) {
                    items(fileChoices.size) { index ->
                        val file = fileChoices[index]
                        TextButton(
                            onClick = {
                                fileChoices = emptyList()
                                actions.performFileAction(listOf(file), choiceAction)
                            },
                            modifier = Modifier.heightIn(min = 48.dp)
                        ) { Text(file.file.name, color = c.text.primary) }
                    }
                }
            },
            confirmButton = { TextButton(onClick = { fileChoices = emptyList() }) { Text("Cancel") } }
        )
    }

    val stateVersion by UniSyncBridge.stateVersion.collectAsState()
    val status by UniSyncBridge.status.collectAsState()
    LaunchedEffect(stateVersion, status != null, page) {
        if (status == null) {
            summary = WorkspaceSummary()
        } else {
            val previous = summary
            summary = withContext(Dispatchers.IO) {
                runCatching { WorkspaceSummary.from(UniSyncBridge.workspace("workspace.summary")) }
                    .getOrDefault(previous)
            }
            if (previous.mailPaused && !summary.mailPaused) {
                org.unisync.android.ui.screens.MailCodes.resume(context.applicationContext)
            }
        }
    }
    val bridgeRelayActive by UniSyncBridge.relayConfigured.collectAsState()
    val pending by PendingDeletes.pending.collectAsState()
    val undoable = pending.filterValues { it.space == summary.clipScope }
    LaunchedEffect(summary.space) {
        snackbar.currentSnackbarData?.takeIf { it.visuals.actionLabel == DELETE_UNDO_LABEL }?.dismiss()
    }
    var query by rememberSaveable { mutableStateOf("") }
    var pinnedOnly by rememberSaveable { mutableStateOf(false) }
    var selectedPeerId by rememberSaveable { mutableStateOf<String?>(null) }
    val peerId = selectedPeerId?.takeIf { id -> status?.peers?.any { it.deviceId == id } == true }
    var transferHistoryRequested by rememberSaveable { mutableStateOf(false) }
    var pairingReturn by rememberSaveable { mutableStateOf<AppTab?>(null) }
    var filterOrdinal by rememberSaveable { mutableIntStateOf(ClipFilter.ALL.ordinal) }
    val filter = ClipFilter.entries[filterOrdinal.coerceIn(0, ClipFilter.entries.size - 1)]
    var otpConfig by remember { mutableStateOf(OtpConfig()) }
    var otpConfigReady by remember { mutableStateOf(false) }
    var showCodeSetup by rememberSaveable { mutableStateOf(false) }
    var showSoftwareUpdates by rememberSaveable { mutableStateOf(false) }
    var syncing by remember { mutableStateOf(false) }

    LaunchedEffect(openCodesRequested) {
        if (openCodesRequested) {
            showShelf = false
            dropState.clear()
            page = null
            sourceId = null
            filterOrdinal = ClipFilter.CODES.ordinal
            pinnedOnly = false
            onConsumeOpenCodes()
        }
    }

    // Floating dock navigation: reselecting the active destination scrolls it to the top.
    fun onDockSelected(target: DockTab) {
        pairingReturn = null
        navigateToPage(null)
        if (dropState.selectionArmed || dropState.selectionActive) dropState.clear()
        when (target) {
            DockTab.CLIPS -> {
                if (tab == AppTab.CLIPBOARD && filter == ClipFilter.ALL && !pinnedOnly) {
                    scope.launch { clipboardListState.animateScrollToItem(0) }
                } else {
                    filterOrdinal = ClipFilter.ALL.ordinal
                    pinnedOnly = false
                    query = ""
                    onTabChange(AppTab.CLIPBOARD)
                }
            }
            DockTab.CODES -> {
                if (tab == AppTab.CLIPBOARD && filter == ClipFilter.CODES && !pinnedOnly) {
                    scope.launch { clipboardListState.animateScrollToItem(0) }
                } else {
                    filterOrdinal = ClipFilter.CODES.ordinal
                    pinnedOnly = false
                    onTabChange(AppTab.CLIPBOARD)
                }
            }
            DockTab.TRANSFERS -> {
                if (tab == AppTab.SEND) scope.launch { sendListState.animateScrollToItem(0) }
                else onTabChange(AppTab.SEND)
            }
            DockTab.SETTINGS -> {
                if (tab == AppTab.SETTINGS) scope.launch { settingsListState.animateScrollToItem(0) }
                else onTabChange(AppTab.SETTINGS)
            }
        }
    }

    // A notification can leave Devices without Back, and that visit must not decide where a later one returns.
    LaunchedEffect(tab) { if (tab != AppTab.CIRCLE) pairingReturn = null }

    fun openDevices(from: AppTab? = null) {
        if (dropState.selectionArmed || dropState.selectionActive) dropState.clear()
        pairingReturn = from
        page = null
        sourceId = null
        onTabChange(AppTab.CIRCLE)
    }

    val selecting = page == null && tab == AppTab.CLIPBOARD && (dropState.selectionArmed || dropState.selectionActive)
    BackHandler(enabled = selecting || tab != AppTab.CLIPBOARD || query.isNotEmpty() || pinnedOnly || peerId != null || filter != ClipFilter.ALL) {
        if (selecting) {
            dropState.clear()
        } else if (tab == AppTab.CIRCLE && pairingReturn != null) {
            onTabChange(checkNotNull(pairingReturn))
            pairingReturn = null
        } else if (tab == AppTab.CLIPBOARD) {
            if (query.isNotEmpty()) query = ""
            else if (pinnedOnly) pinnedOnly = false
            else if (peerId != null) selectedPeerId = null
            else if (filter != ClipFilter.ALL) filterOrdinal = ClipFilter.ALL.ordinal
        } else {
            onTabChange(if (tab == AppTab.CAPTURE) AppTab.SETTINGS else AppTab.CLIPBOARD)
        }
    }

    // The Join form consumes its launch entry before the engine necessarily supplies its first status.
    val joiningTeam = teamInviteInFlight || (teamJoinRouteActive && page == WorkspacePage.MEMBERS)
    val pairingPrompt = rememberVisiblePairingPrompt(status?.nearbyPairing, joiningTeam)
    UpgradeGuide(
        blocked = status == null || status?.nearbyPairing?.incoming == true || joiningTeam ||
            fileChoices.isNotEmpty() || deletion.confirming,
        onOpenSettings = { onTabChange(AppTab.SETTINGS) }
    )

    pairingPrompt?.let { prompt ->
        var responding by remember(prompt.requestId) { mutableStateOf(false) }
        fun respond(approve: Boolean, useTeams: Boolean = false) {
            responding = true
            scope.launch {
                val result = withContext(Dispatchers.IO) {
                    runCatching { UniSyncBridge.respondToNearbyPairing(prompt.requestId, approve) }.getOrNull()
                }
                if (result?.optBoolean("ok") == true) {
                    // The dialog stays until the other device answers, so it can still be cancelled.
                    if (approve) responding = false
                    if (approve) actions.confirmFeedback() else actions.rejectFeedback()
                } else {
                    responding = false
                    actions.rejectFeedback()
                    if (!useTeams) actions.message(result?.optString("error") ?: "Pairing request expired")
                }
                if (useTeams) {
                    openTeamJoin(TeamJoinEntry.NearbyDevice(prompt.deviceName, prompt.platform))
                    actions.message(if (result?.optBoolean("ok") == true) {
                        "Personal pairing declined. Review the nearby device before sending a team request."
                    } else {
                        "The pairing request may have ended. Review the nearby device before sending a team request."
                    })
                }
            }
        }
        NearbyPairingDialog(
            prompt = prompt,
            enabled = !responding,
            onPair = { respond(true) },
            onDecline = { respond(false) },
            onUseTeams = { respond(false, useTeams = true) }
        )
    }

    val releasePrefs = remember(context) { UniSyncPrefs.prefs(context) }
    var updateInfo by remember { mutableStateOf<UpdateCheckInfo?>(null) }

    var dismissedVersion by remember {
        mutableStateOf(releasePrefs.getString("dismissedUpdateVersion", null))
    }

    LifecycleEventEffect(Lifecycle.Event.ON_RESUME) {
        if (prefs.screenshots && (!canReadNewScreenshots(context) ||
                !UniSyncPrefs.screenshots(context))) {
            prefs.updateScreenshots(false)
        }
        if (UniSyncForegroundService.resumeIfAllowed(context)) {
            scope.launch(Dispatchers.IO) {
                if (UniSyncForegroundService.awaitEngine()) {
                    runCatching { UniSyncBridge.refreshConnectivity() }
                }
            }
        }
        // Kept in preferences so rotation or relaunch doesn't check again on the same day.
        val now = System.currentTimeMillis()
        if (now - releasePrefs.getLong("lastUpdateCheckMs", 0L) !in 0 until 86_400_000L) {
            releasePrefs.edit().putLong("lastUpdateCheckMs", now).apply()
            scope.launch {
                val info = withContext(Dispatchers.IO) { UniSyncBridge.checkForUpdates().getOrNull() }
                if (info != null) updateInfo = info
                // Look again next time if the check failed or there is an update still to offer.
                if (info == null || info.updateAvailable) releasePrefs.edit().remove("lastUpdateCheckMs").apply()
            }
        }
    }

    val tabStates = rememberSaveableStateHolder()
    val awaitHistoryStartup: suspend () -> Unit = {
        if (UniSyncBridge.status.value == null && !UniSyncForegroundService.isStoppedByUser(context)) {
            // Bounded wait. A failed startup still reaches the normal query and Retry UI.
            UniSyncForegroundService.awaitEngine()
        }
    }
    val history = remember(filter, pinnedOnly, peerId, summary.space, status?.deviceId) {
        ClipboardHistory(query, filter, peerId, pinnedOnly, awaitStartup = awaitHistoryStartup)
    }
    LaunchedEffect(history, query, stateVersion) {
        if (query.isNotBlank()) delay(120)
        history.search(query)
    }
    LaunchedEffect(stateVersion) {
        val loadedOtpConfig = withContext(Dispatchers.IO) {
            runCatching { UniSyncBridge.getOtpConfig() }.getOrNull()
        }
        if (loadedOtpConfig != null) {
            otpConfig = loadedOtpConfig
            otpConfigReady = true
            OtpCaptureCoordinator.syncConfigPrefs(context, loadedOtpConfig)
        }
    }

    val lifecycleOwner = LocalLifecycleOwner.current

    // Runs only while the app is on screen.
    // Gentle periodic presence refresh via shared debounced UniSyncBridge status flow.
    LaunchedEffect(Unit) {
        lifecycleOwner.repeatOnLifecycle(Lifecycle.State.STARTED) {
            while (true) {
                UniSyncBridge.refreshStatus(force = true)
                delay(5_000)
            }
        }
    }

    LaunchedEffect(actions) { PendingDeletes.failures.collect { actions.message(it) } }

    // Remote arrival Snackbars (DESIGN.md §8.6): coalesce rapid bursts and offer one-tap Copy.
    LaunchedEffect(prefs.remoteArrivals, summary.space) {
        if (!prefs.remoteArrivals) return@LaunchedEffect
        val batch = mutableListOf<PasteItem>()
        var flushJob: Job? = null
        UniSyncBridge.remotePastes.collect { item ->
            batch.add(item)
            flushJob?.cancel()
            flushJob = launch {
                delay(450)
                val snapshot = batch.toList()
                batch.clear()
                if (snapshot.isEmpty()) return@launch
                val latest = snapshot.last()
                val actorName = latest.updatedDeviceId?.let { actorId ->
                    status?.peers?.firstOrNull { it.deviceId == actorId }?.deviceName
                }
                val device = actorName?.ifBlank { null }
                    ?: latest.originDeviceName.ifBlank { "Paired device" }
                val message = if (snapshot.size == 1) {
                    "↓ From $device · ${latest.kind().label}"
                } else {
                    "↓ ${snapshot.size} items from $device"
                }
                val res = snackbar.showClipResult(message, actionLabel = "Copy")
                if (res == SnackbarResult.ActionPerformed) {
                    actions.copy(latest)
                }
            }
        }
    }

    // E2EE chip shows "syncing" for at least 1.2 s after engine activity.
    LaunchedEffect(stateVersion) {
        if (stateVersion > 0L) {
            syncing = true
            delay(1_200)
            syncing = false
        }
    }

    val items = history.visibleItems(nowMs)
    val hasActiveOtps = items.any { it.isOtp }

    // Relative times tick every 30 s; every second while an undo countdown or live OTP timer is visible.
    val fastTick = undoable.isNotEmpty() || hasActiveOtps || history.hasGrants
    LaunchedEffect(fastTick) {
        while (true) {
            delay(if (fastTick) 1_000L else 30_000L)
            nowMs = System.currentTimeMillis()
        }
    }

    val relayConfigured = bridgeRelayActive || status?.relayConfigured == true || prefs.relayActive
    val chip = buildE2eeChip(status, syncing, relayConfigured)


    val visibleItems = items.filter { it.id !in pending }
    val selectedClips = visibleItems.filter { !it.isOtp && it.id in dropState.selectedIds }
    // Drag-to-drop: dropping the selection on a device asks first; the Paste Queue accepts directly.
    fun onDropTarget(target: DropTarget) {
        when (target.kind) {
            DropTargetKind.DEVICE -> dropState.requestSendToDevice(target)
            DropTargetKind.PASTE_QUEUE -> {
                val ids = selectedClips.map { it.id }
                if (ids.isEmpty()) return
                scope.launch {
                    val result = withContext(Dispatchers.IO) {
                        runCatching {
                            val args = CopiedStackCodec.encodeLoadArgs(ids, replace = false)
                            CopiedStackCodec.parseLoadResponse(UniSyncBridge.workspace(StackOps.LOAD, args))
                        }.getOrNull()
                    }
                    val loaded = result?.loaded ?: 0
                    if (loaded > 0) {
                        actions.confirmFeedback()
                        dropState.clear()
                        actions.message(if (loaded == 1) "Queued 1 clip in the Paste Queue" else "Queued $loaded clips in the Paste Queue")
                    } else if (loaded == 0 && (result?.skippedDuplicates ?: 0) > 0) {
                        actions.message("Already in Paste Queue")
                    } else {
                        actions.rejectFeedback()
                        actions.message("Couldn't queue these clips")
                    }
                }
            }
        }
    }


    val activeOtpCount = visibleItems.count { it.isOtp }
    val secondsLeft = undoable.values.minOfOrNull { it.deadlineMs }?.let { ((it - nowMs + 999) / 1000L).toInt().coerceIn(0, 60) } ?: 0
    val dockTab = dockTabFor(tab, filter)
    val dropTargets = remember(status?.peers) {
        status?.peers.orEmpty()
            .filterNot { it.isSelf }
            .map { DropTarget(DropTargetKind.DEVICE, it.deviceName, deviceId = it.deviceId, online = it.connected) }
            .plus(DropTarget(DropTargetKind.PASTE_QUEUE, "Paste Queue"))
    }

    deletion.Confirmation(visibleItems, PendingDeletes.windowMs / 1000)

    // Confirm before sending dragged clips to a paired device; cancel keeps the selection.
    dropState.pendingConfirm?.let { target ->
        val count = selectedClips.size
        AlertDialog(
            onDismissRequest = { if (!share.sendingSelection) dropState.cancelConfirm() },
            containerColor = c.surface.floating,
            titleContentColor = c.text.primary,
            textContentColor = c.text.secondary,
            shape = RoundedCornerShape(16.dp),
            title = { Text("Send to ${target.label}?") },
            text = {
                Text(when {
                    selectedClips.any { it.isAttachment } -> "Send the original files to ${target.label} through Transfers. Text clips sync to history."
                    count == 1 -> "Send 1 selected clip to ${target.label}."
                    else -> "Send $count selected clips to ${target.label}."
                })
            },
            confirmButton = {
                TextButton(enabled = !share.sendingSelection, onClick = {
                    val peer = status?.peers?.firstOrNull { !it.isSelf && it.deviceId == target.deviceId }
                    if (peer != null && selectedClips.isNotEmpty()) {
                        share.sendSelection(context, selectedClips, peer)
                    } else {
                        dropState.cancelConfirm()
                        actions.rejectFeedback()
                        actions.message("The selection or device is no longer available.")
                    }
                }) { Text(if (share.sendingSelection) "Sending…" else "Send", color = c.accent.fg) }
            },
            dismissButton = {
                TextButton(enabled = !share.sendingSelection, onClick = { dropState.cancelConfirm() }) { Text("Cancel") }
            }
        )
    }

    BoxWithConstraints(Modifier.fillMaxSize()) {
        val useRail = DockNavigationLogic.useNavigationRail(maxWidth.value)
        val bottomDockMode = resolveBottomDockMode(
            dragging = dropState.dragging,
            selecting = selecting,
            useRail = useRail
        )
        val dockHorizontalPadding = if (maxWidth < 340.dp) 12.dp else UniSyncSpacing.screen

        val overlayDock = page == null && !useRail && bottomDockMode != BottomDockMode.NONE
        val backdrop = rememberDockBackdrop(overlayDock)
        Scaffold(
            containerColor = c.surface.canvas,
            topBar = {
                Column {
                    if (page != null) Spacer(Modifier.statusBarsPadding())
                    if (page == null) UniSyncTopBar(
                        chip = chip,
                        title = topBarTitle(tab),
                        scrolled = isScrolled,
                        onChipClick = { if (tab != AppTab.CIRCLE) openDevices(tab) },
                        hideContent = hideContent,
                        onCaptureNow = (actions::captureNow).takeUnless { tab == AppTab.CAPTURE || selecting }
                    )
                    // Capture has its own Start and Stop control.
                    if (page != null || tab != AppTab.CAPTURE) SyncOffBar { actions.message("Couldn't start background sync") }
                    updateInfo?.takeIf {
                        page == null && tab != AppTab.SETTINGS && it.shouldPrompt(dismissedVersion)
                    }?.let { info ->
                        Row(
                            modifier = Modifier.fillMaxWidth().padding(horizontal = 12.dp),
                            verticalAlignment = Alignment.CenterVertically
                        ) {
                            Text("UniSync v${info.latestVersion} available", Modifier.weight(1f), color = c.text.primary)
                            TextButton(onClick = {
                                showSoftwareUpdates = true
                                onTabChange(AppTab.SETTINGS)
                            }) { Text("Review") }
                            TextButton(onClick = {
                                dismissedVersion = info.latestVersion
                                releasePrefs.edit().putString("dismissedUpdateVersion", info.latestVersion).apply()
                            }) { Text("Not now") }
                        }
                    }
                }
            },
            // Scaffold measures this slot for every tab, detail page and snackbar.
            bottomBar = {
                if (bottomDockMode != BottomDockMode.NONE) {
                    Box(
                        modifier = Modifier
                            .fillMaxWidth()
                            .windowInsetsPadding(
                                WindowInsets.navigationBars
                                    .union(WindowInsets.mandatorySystemGestures.only(WindowInsetsSides.Bottom))
                                    .union(WindowInsets.displayCutout.only(WindowInsetsSides.Horizontal))
                                    .only(WindowInsetsSides.Bottom + WindowInsetsSides.Horizontal)
                            )
                            .padding(horizontal = dockHorizontalPadding)
                            .dockClearance(),
                        contentAlignment = Alignment.Center
                    ) {
                        CompositionLocalProvider(LocalDockBackdrop provides backdrop) {
                            UniSyncBottomDock(
                                mode = bottomDockMode,
                                dockTab = dockTab,
                                onDockSelected = { onDockSelected(it) },
                                onOpenShelf = { showShelf = true },
                                shelfBadge = summary.inbox + summary.requests,
                                selectedClips = selectedClips,
                                peers = status?.peers.orEmpty(),
                                dropTargets = dropTargets,
                                dropState = dropState,
                                onCopySelected = { actions.copyTogether(selectedClips) },
                                onShareSelected = { share.open(selectedClips, fromSelection = true) },
                                onSetPinnedSelected = { actions.pinTogether(selectedClips, it) },
                                onDeleteSelected = { deletion.request(selectedClips) },
                                onSendSelectedTo = ::onDropTarget,
                                onSendSelectedToTeam = {
                                    val ids = selectedClips.joinToString(",") { it.id }
                                    dropState.clear()
                                    navigateToPage(WorkspacePage.DISPATCH, ids)
                                }
                            )
                        }
                    }
                }
            },
            snackbarHost = {
                SnackbarHost(snackbar) { data ->
                    Snackbar(
                        snackbarData = data,
                        shape = RoundedCornerShape(12.dp),
                        containerColor = c.surface.floating,
                        contentColor = c.text.primary,
                        actionColor = c.accent.fg
                    )
                }
            }
        ) { padding ->
            // Let top-level lists scroll behind the capsule. Detail pages keep their own
            // layout above it, and Scaffold still positions snackbars above every dock mode.
            val direction = LocalLayoutDirection.current
            val bodyPadding = if (overlayDock) PaddingValues(
                start = padding.calculateStartPadding(direction),
                end = padding.calculateEndPadding(direction),
                top = padding.calculateTopPadding()
            ) else padding
            Row(
                modifier = Modifier
                    .fillMaxSize()
                    .padding(bodyPadding)
                    .consumeWindowInsets(bodyPadding)
                    .then(backdrop?.source ?: Modifier)
                    .background(c.surface.canvas)
            ) {
                if (useRail) {
                    Box(
                        modifier = Modifier
                            .fillMaxHeight()
                            .windowInsetsPadding(
                                WindowInsets.navigationBars
                                    .union(WindowInsets.displayCutout)
                                    .only(WindowInsetsSides.Start + WindowInsetsSides.Bottom)
                            )
                            .padding(start = 12.dp, top = 8.dp, end = 8.dp, bottom = 12.dp),
                        contentAlignment = Alignment.Center
                    ) {
                        FloatingNavRail(
                            selected = dockTab,
                            onSelect = { onDockSelected(it) },
                            onOpenShelf = { showShelf = true },
                            shelfBadge = summary.inbox + summary.requests
                        )
                    }
                }
                Box(
                    modifier = Modifier
                        .weight(1f)
                        .fillMaxHeight()
                ) {
                    Box(
                        modifier = Modifier
                            .align(Alignment.TopCenter)
                            .widthIn(max = 840.dp)
                            .fillMaxSize()
                    ) {
                        val workspace = page
                        if (workspace != null) {
                            // Several selected clips arrive as one comma-separated value.
                            WorkspaceDetail(
                                workspace, sourceId?.split(',').orEmpty(), actions, hideContent, { openDevices(tab) },
                                onOpenTransfers = {
                                    transferHistoryRequested = true
                                    page = null
                                    sourceId = null
                                    onTabChange(AppTab.SEND)
                                }
                            ) {
                                navigateToPage(null)
                            }
                        } else Crossfade(
                            targetState = tab,
                            animationSpec = tween(if (ValueAnimator.areAnimatorsEnabled()) 180 else 0),
                            modifier = Modifier.fillMaxSize(),
                            label = "tab"
                        ) { current ->
                            // Drafts, choices and searches in a tab come back when the tab does.
                            val inset = if (overlayDock) padding.calculateBottomPadding() else 0.dp
                            CompositionLocalProvider(LocalDockInset provides inset) {
                                tabStates.SaveableStateProvider(current) { when (current) {
                                    AppTab.CLIPBOARD -> ClipboardScreen(
                                        items = visibleItems,
                                        status = status,
                                        query = query,
                                        onQueryChange = { query = it },
                                        filter = filter,
                                        onFilterChange = { filterOrdinal = it.ordinal },
                                        pinnedOnly = pinnedOnly,
                                        onTogglePinned = { pinnedOnly = !pinnedOnly },
                                        selectedPeerId = peerId,
                                        onPeerChange = { selectedPeerId = it },
                                        loading = history.loading,
                                        loadFailed = history.failed,
                                        hasMore = history.hasMore,
                                        onLoadMore = { scope.launch { history.load(append = history.hasMore && !history.failed) } },
                                        pendingRemovalCount = undoable.values.count { it.deadlineMs > nowMs },
                                        pendingSecondsLeft = secondsLeft,
                                        nowMs = nowMs,
                                        actions = actions,
                                        onUndoRemovals = {
                                            snackbar.currentSnackbarData?.takeIf { it.visuals.actionLabel == DELETE_UNDO_LABEL }?.dismiss()
                                            undoable.forEach { (id, offer) -> PendingDeletes.undo(id, offer) }
                                        },
                                        otpConfig = otpConfig,
                                        otpConfigReady = otpConfigReady,
                                        notificationCodeId = notificationCodeId,
                                        onConsumeNotificationCode = onConsumeNotificationCode,
                                        onSetUpCodes = {
                                            showCodeSetup = true
                                            onTabChange(AppTab.SETTINGS)
                                        },
                                        activeOtpCount = activeOtpCount,
                                        onWorkspace = ::navigateToPage,
                                        activeSpace = summary.space,
                                        listState = clipboardListState,
                                        dropState = dropState,
                                        onDrop = ::onDropTarget,
                                        onPairDevice = { openDevices(AppTab.CLIPBOARD) },
                                        edgeTimelineSide = prefs.edgeTimelineSide,
                                        onRequestDelete = deletion::request
                                    )
                                    AppTab.SEND -> SendFilesScreen(
                                        prefs = prefs,
                                        status = status,
                                        actions = actions,
                                        onPairDevice = { openDevices(AppTab.SEND) },
                                        listState = sendListState,
                                        openHistory = transferHistoryRequested,
                                        onHistoryOpened = { transferHistoryRequested = false }
                                    )
                                    AppTab.CIRCLE -> CircleScreen(
                                        status = status,
                                        actions = actions,
                                        active = tab == AppTab.CIRCLE,
                                        openScanner = scannerRequested,
                                        onScannerOpened = onConsumeScanner,
                                        onJoinTeam = { openTeamJoin(TeamJoinEntry.Choose) },
                                        onBack = pairingReturn?.let { destination ->
                                            { pairingReturn = null; onTabChange(destination) }
                                        },
                                        listState = circleListState
                                    )
                                    AppTab.TEAMS -> WorkspaceHome(summary, teamsListState) { navigateToPage(it) }
                                    AppTab.CAPTURE -> CaptureScreen(
                                        prefs = prefs,
                                        actions = actions,
                                        listState = captureListState
                                    )
                                    AppTab.SETTINGS -> SettingsScreen(
                                        prefs = prefs,
                                        status = status,
                                        actions = actions,
                                        otpConfig = otpConfig,
                                        onOtpConfigUpdated = { otpConfig = it },
                                        showCodeSetup = showCodeSetup,
                                        onCodeSetupOpened = { showCodeSetup = false },
                                        onWorkspace = { navigateToPage(it) },
                                        onCaptureSettings = { onTabChange(AppTab.CAPTURE) },
                                        onOpenDevices = { openDevices(AppTab.SETTINGS) },
                                        onOpenCodes = {
                                            filterOrdinal = ClipFilter.CODES.ordinal
                                            pinnedOnly = false
                                            onTabChange(AppTab.CLIPBOARD)
                                        },
                                        initialUpdate = updateInfo,
                                        showSoftwareUpdates = showSoftwareUpdates,
                                        onSoftwareUpdatesOpened = { showSoftwareUpdates = false },
                                        onUpdateChecked = { updateInfo = it },
                                        listState = settingsListState
                                    )
                                } }
                            }
                        }
                    }

                    if (showShelf) {
                        // Query all pins in the active space, independent of feed search, lens and peer.
                        val pins = remember(summary.space, status?.deviceId) {
                            ClipboardHistory("", ClipFilter.PINNED, null, awaitStartup = awaitHistoryStartup)
                        }
                        LaunchedEffect(pins, stateVersion) {
                            pins.load()
                            while (pins.hasMore && !pins.failed) pins.load(append = true)
                        }
                        QuickShelfSheet(
                            pinnedItems = pins.visibleItems(nowMs).filter { it.isPinned && it.id !in pending },
                            summary = summary,
                            actions = actions,
                            onOpenPage = { target ->
                                showShelf = false
                                dropState.clear()
                                navigateToPage(target)
                            },
                            onOpenCircle = {
                                showShelf = false
                                openDevices(tab.takeUnless { it == AppTab.CIRCLE })
                            },
                            onOpenTeam = {
                                showShelf = false
                                dropState.clear()
                                page = null
                                sourceId = null
                                onTabChange(AppTab.TEAMS)
                            },
                            onDismiss = { showShelf = false }
                        )
                    }
                }
            }
        }

        if (dropState.dragging) ClipDragGhost(dropState)
    }
}

@Composable
internal fun UniSyncBottomDock(
    mode: BottomDockMode,
    dockTab: DockTab?,
    onDockSelected: (DockTab) -> Unit,
    onOpenShelf: () -> Unit,
    shelfBadge: Int,
    selectedClips: List<PasteItem>,
    peers: List<org.unisync.android.nativebridge.PeerInfo>,
    dropTargets: List<DropTarget>,
    dropState: ClipDropState,
    onCopySelected: () -> Unit,
    onShareSelected: () -> Unit,
    onSetPinnedSelected: (Boolean) -> Unit,
    onDeleteSelected: () -> Unit,
    onSendSelectedTo: (DropTarget) -> Unit,
    onSendSelectedToTeam: () -> Unit,
    modifier: Modifier = Modifier
) {
    AnimatedContent(
        targetState = mode,
        transitionSpec = {
            val ms = if (ValueAnimator.areAnimatorsEnabled()) 180 else 0
            fadeIn(tween(ms)) togetherWith fadeOut(tween(ms))
        },
        contentAlignment = Alignment.Center,
        modifier = modifier,
        label = "bottom-dock"
    ) { activeMode ->
        when (activeMode) {
            BottomDockMode.DROP_TARGETS -> DropTargetsDock(targets = dropTargets, dropState = dropState)
            BottomDockMode.SELECTION -> SelectionActionDock(
                clips = selectedClips,
                peers = peers,
                onCopy = onCopySelected,
                onShare = onShareSelected,
                onSetPinned = onSetPinnedSelected,
                onDelete = onDeleteSelected,
                onSendTo = onSendSelectedTo,
                onSendToTeam = onSendSelectedToTeam
            )
            BottomDockMode.NAVIGATION -> FloatingDock(
                selected = dockTab,
                onSelect = onDockSelected,
                onOpenShelf = onOpenShelf,
                shelfBadge = shelfBadge
            )
            BottomDockMode.NONE -> Unit
        }
    }
}

/**
 * Scroll-reactive top app bar (min 64 dp for 200% font scaling):
 * transitions smoothly from `surface.canvas` to `surface.base` with bottom hairline when scrolled.
 */
@Composable
internal fun UniSyncTopBar(
    chip: org.unisync.android.ui.state.E2eeChipModel,
    scrolled: Boolean,
    onChipClick: () -> Unit,
    hideContent: () -> Unit,
    onCaptureNow: (() -> Unit)?,
    title: String = "UniSync"
) {
    val c = UniSyncTheme.colors
    val fontScale = LocalDensity.current.fontScale
    val targetBg = if (scrolled) c.surface.base else c.surface.canvas
    val bgColor by animateColorAsState(
        targetValue = targetBg,
        animationSpec = tween(if (ValueAnimator.areAnimatorsEnabled()) 180 else 0),
        label = "topbar-bg"
    )
    Column(modifier = Modifier.background(bgColor)) {
        BoxWithConstraints(
            modifier = Modifier
                .fillMaxWidth()
                .windowInsetsPadding(
                    WindowInsets.statusBars
                        .union(WindowInsets.displayCutout.only(WindowInsetsSides.Top + WindowInsetsSides.Horizontal))
                        .union(WindowInsets.navigationBars.only(WindowInsetsSides.Horizontal))
                )
        ) {
            val hideTitle = fontScale > 1.3f || maxWidth < 340.dp || (maxWidth < 360.dp && fontScale > 1.1f)
            Column {
                Row(
                    modifier = Modifier
                        .fillMaxWidth()
                        .heightIn(min = 64.dp)
                        .padding(start = UniSyncSpacing.screen, end = 4.dp, top = 8.dp, bottom = 8.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(6.dp)
                ) {
                    UniSyncMark(size = 32.dp)
                    if (!hideTitle) Text(
                        title,
                        style = MaterialTheme.typography.titleLarge,
                        color = c.text.primary,
                        modifier = Modifier.weight(1f).asHeading(),
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis
                    )
                    E2eeStatusChip(
                        model = chip,
                        onClick = onChipClick,
                        modifier = if (hideTitle) Modifier.weight(1f) else Modifier
                    )
                    Row(verticalAlignment = Alignment.CenterVertically) {
                        UniSyncIconButton(
                            icon = UniSyncIcons.VisibilityOff,
                            contentDescription = "Hide content",
                            onClick = hideContent,
                            tint = c.text.secondary
                        )
                        if (onCaptureNow != null) UniSyncIconButton(
                            icon = UniSyncIcons.Capture,
                            contentDescription = "Sync clipboard",
                            onClick = onCaptureNow,
                            tint = c.accent.fg
                        )
                    }
                }
                if (hideTitle && title != "UniSync") {
                    Text(
                        title,
                        Modifier.padding(start = UniSyncSpacing.screen, bottom = 8.dp).asHeading(),
                        style = MaterialTheme.typography.titleLarge,
                        color = c.text.primary
                    )
                }
            }
        }
        if (scrolled) {
            HorizontalDivider(Modifier.testTag("top-bar-divider"), color = c.border.subtle)
        }
    }
}
